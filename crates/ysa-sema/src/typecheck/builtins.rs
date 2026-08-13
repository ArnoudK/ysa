use super::{
    AbiKind, AggregateKind, AggregateType, AllocatorKind, Arc, CanonicalPath, ContainerId,
    DeclHead, Diagnostic, Expr, ExprAnalysisCtx, ExprKind, MemoryOrder, ResolvedKind, ResolvedName,
    Span, TargetArchValue, TargetKindValue, TargetOsValue, Type, Value, resolve_import_target,
    syntax, types_compatible_with_value,
};
use crate::ExternGcMode;
use syntax::BuiltinKind;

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
            evaluate_no_arg_builtin("@createGC", Type::Gc, callee.span, args, diagnostics)
        }
        ExprKind::Builtin(BuiltinKind::GcAllocator) => evaluate_gc_receiver_builtin(
            "gc.allocator",
            Type::Allocator,
            Some(Value::Allocator(AllocatorKind::Gc)),
            callee.span,
            args,
            diagnostics,
        ),
        ExprKind::Builtin(BuiltinKind::CreateAlloc) => {
            evaluate_create_alloc_builtin(callee.span, args, diagnostics)
        }
        ExprKind::Builtin(BuiltinKind::Null) => {
            evaluate_null_builtin(callee.span, args, diagnostics)
        }
        ExprKind::Builtin(BuiltinKind::CompileError) => {
            evaluate_compile_error_builtin(callee.span, args, diagnostics)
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
        ExprKind::Builtin(BuiltinKind::GcCollect) => evaluate_gc_receiver_builtin(
            "gc.collect",
            Type::U64,
            None,
            callee.span,
            args,
            diagnostics,
        ),
        ExprKind::Builtin(BuiltinKind::GcSpawn) => {
            super::gc_threads::evaluate_gc_spawn(callee.span, args, diagnostics)
        }
        ExprKind::Builtin(BuiltinKind::AllocatorRealloc) => {
            evaluate_allocator_realloc(callee.span, args, diagnostics)
        }
        ExprKind::Builtin(BuiltinKind::AllocatorFree) => {
            evaluate_allocator_free(callee.span, args, diagnostics)
        }
        ExprKind::Builtin(
            kind @ (BuiltinKind::Extern
            | BuiltinKind::CVarArg
            | BuiltinKind::CallbackBorrowed
            | BuiltinKind::CallbackRetained),
        ) => evaluate_ffi_builtin(kind, callee.span, args, diagnostics),
        ExprKind::Builtin(BuiltinKind::Closure) => {
            evaluate_closure_builtin(callee.span, args, diagnostics)
        }
        ExprKind::Builtin(BuiltinKind::Target) => {
            evaluate_no_arg_builtin("@target", Type::Target, callee.span, args, diagnostics)
        }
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
        _ => (Type::Unknown, None, None),
    }
}

fn evaluate_link_set_builtin(
    args: &[Expr],
    diagnostics: &mut Vec<Diagnostic>,
) -> (Type, Option<Value>, Option<Arc<ResolvedName>>) {
    for arg in args {
        if !matches!(arg.ty, Type::Link | Type::LinkSet | Type::Unknown) {
            diagnostics.push(Diagnostic::builtin_argument_expectation_mismatch(
                "@linkSet",
                format!("`Link` or `LinkSet` arguments, got `{}`", arg.ty.display()),
                Some(arg.span),
            ));
            return (Type::Unknown, None, None);
        }
    }
    (Type::LinkSet, None, None)
}

fn evaluate_closure_builtin(
    callee_span: Span,
    args: &[Expr],
    diagnostics: &mut Vec<Diagnostic>,
) -> (Type, Option<Value>, Option<Arc<ResolvedName>>) {
    if args.len() != 2 {
        diagnostics.push(Diagnostic::builtin_argument_count_mismatch(
            "@closure",
            "an environment-taking procedure and its environment pointer",
            Some(callee_span),
        ));
        return (Type::Unknown, None, None);
    }
    let Type::Proc {
        params,
        c_variadic: false,
        return_type,
    } = &args[0].ty
    else {
        diagnostics.push(Diagnostic::builtin_argument_expectation_mismatch(
            "@closure",
            "a non-variadic procedure as its first argument",
            Some(args[0].span),
        ));
        return (Type::Unknown, None, None);
    };
    let Some(environment_param) = params.first() else {
        diagnostics.push(Diagnostic::builtin_argument_expectation_mismatch(
            "@closure",
            "a procedure whose first parameter is the explicit environment pointer",
            Some(args[0].span),
        ));
        return (Type::Unknown, None, None);
    };
    let Type::Pointer {
        gc_managed: false,
        allocator,
        ..
    } = &args[1].ty
    else {
        diagnostics.push(Diagnostic::builtin_argument_expectation_mismatch(
            "@closure",
            "a non-GC environment pointer as its second argument",
            Some(args[1].span),
        ));
        return (Type::Unknown, None, None);
    };
    if matches!(allocator, Some(AllocatorKind::Stack))
        || (allocator.is_none() && matches!(args[1].kind, ExprKind::AddressOf(_)))
    {
        diagnostics.push(Diagnostic::builtin_argument_expectation_mismatch(
            "@closure",
            "an explicitly allocated non-stack environment pointer",
            Some(args[1].span),
        ));
        return (Type::Unknown, None, None);
    }
    if !types_compatible_with_value(&environment_param.ty, &args[1].ty, None) {
        diagnostics.push(Diagnostic::builtin_argument_expectation_mismatch(
            "@closure",
            format!(
                "an environment pointer compatible with `{}`",
                environment_param.ty.display()
            ),
            Some(args[1].span),
        ));
        return (Type::Unknown, None, None);
    }
    if !matches!(args[0].const_value, Some(Value::ProcRef { .. })) {
        diagnostics.push(Diagnostic::builtin_argument_expectation_mismatch(
            "@closure",
            "a named procedure as its first argument",
            Some(args[0].span),
        ));
        return (Type::Unknown, None, None);
    }
    (
        Type::Proc {
            params: params[1..].to_vec().into(),
            c_variadic: false,
            return_type: Arc::clone(return_type),
        },
        None,
        None,
    )
}

fn evaluate_ffi_builtin(
    kind: &BuiltinKind,
    span: Span,
    args: &[Expr],
    diagnostics: &mut Vec<Diagnostic>,
) -> (Type, Option<Value>, Option<Arc<ResolvedName>>) {
    match kind {
        BuiltinKind::Extern => evaluate_extern_builtin(span, args, diagnostics),
        BuiltinKind::CVarArg => evaluate_c_var_arg_builtin(span, args, diagnostics),
        BuiltinKind::CallbackBorrowed | BuiltinKind::CallbackRetained => {
            super::ffi_boundaries::evaluate_callback_binding(kind, span, args, diagnostics)
        }
        _ => unreachable!("non-FFI builtin routed to FFI builtin evaluation"),
    }
}

fn evaluate_c_var_arg_builtin(
    callee_span: Span,
    args: &[Expr],
    diagnostics: &mut Vec<Diagnostic>,
) -> (Type, Option<Value>, Option<Arc<ResolvedName>>) {
    if args.len() != 1 {
        diagnostics.push(Diagnostic::builtin_argument_count_mismatch(
            "@cVarArg",
            "one argument",
            Some(callee_span),
        ));
        return (Type::Unknown, None, None);
    }
    let ty = match args[0].ty {
        Type::Bool | Type::I8 | Type::U8 | Type::I16 | Type::U16 | Type::ConstInt => Type::I32,
        Type::F32 | Type::ConstFloat => Type::F64,
        Type::I32
        | Type::U32
        | Type::I64
        | Type::U64
        | Type::F64
        | Type::Pointer { .. }
        | Type::UnknownArray { .. } => args[0].ty.clone(),
        Type::Unknown => Type::Unknown,
        _ => {
            diagnostics.push(Diagnostic::builtin_argument_expectation_mismatch(
                "@cVarArg",
                "a C-promotable integer, float, or pointer value",
                Some(args[0].span),
            ));
            Type::Unknown
        }
    };
    (ty, None, None)
}

fn evaluate_atomic_builtin(
    kind: &BuiltinKind,
    span: Span,
    args: &[Expr],
    diagnostics: &mut Vec<Diagnostic>,
) -> (Type, Option<Value>, Option<Arc<ResolvedName>>) {
    match kind {
        BuiltinKind::AtomicInit => evaluate_atomic_init(span, args, diagnostics),
        BuiltinKind::AtomicLoad => evaluate_atomic_load(span, args, diagnostics),
        BuiltinKind::AtomicStore => evaluate_atomic_store(span, args, diagnostics),
        BuiltinKind::AtomicCompareExchange => {
            evaluate_atomic_compare_exchange(span, args, diagnostics)
        }
        BuiltinKind::AtomicExchange
        | BuiltinKind::AtomicFetchAdd
        | BuiltinKind::AtomicFetchSub
        | BuiltinKind::AtomicFetchAnd
        | BuiltinKind::AtomicFetchOr
        | BuiltinKind::AtomicFetchXor => evaluate_atomic_update(kind, span, args, diagnostics),
        _ => (Type::Unknown, None, None),
    }
}

fn evaluate_atomic_init(
    span: Span,
    args: &[Expr],
    diagnostics: &mut Vec<Diagnostic>,
) -> (Type, Option<Value>, Option<Arc<ResolvedName>>) {
    if !expect_atomic_arg_count("@atomicInit", span, args, 2, diagnostics) {
        return (Type::Unknown, None, None);
    }
    let Some(Value::Type(inner)) = args[0].const_value.as_ref() else {
        atomic_expectation(
            "@atomicInit",
            "a type as its first argument",
            &args[0],
            diagnostics,
        );
        return (Type::Unknown, None, None);
    };
    if !atomic_value_type_supported(inner) {
        atomic_expectation(
            "@atomicInit",
            "an integer, boolean, or non-GC pointer type",
            &args[0],
            diagnostics,
        );
        return (Type::Unknown, None, None);
    }
    if !types_compatible_with_value(inner, &args[1].ty, args[1].const_value.as_ref()) {
        atomic_expectation(
            "@atomicInit",
            format!("an initial value of type `{}`", inner.display()),
            &args[1],
            diagnostics,
        );
        return (Type::Unknown, None, None);
    }
    (Type::Atomic(Arc::new(inner.clone())), None, None)
}

fn evaluate_atomic_load(
    span: Span,
    args: &[Expr],
    diagnostics: &mut Vec<Diagnostic>,
) -> (Type, Option<Value>, Option<Arc<ResolvedName>>) {
    if !expect_atomic_arg_count("@atomicLoad", span, args, 2, diagnostics) {
        return (Type::Unknown, None, None);
    }
    let Some(inner) = atomic_pointee(&args[0], false, "@atomicLoad", diagnostics) else {
        return (Type::Unknown, None, None);
    };
    let Some(order) = atomic_order(&args[1], "@atomicLoad", diagnostics) else {
        return (Type::Unknown, None, None);
    };
    if matches!(order, MemoryOrder::Release | MemoryOrder::AcqRel) {
        atomic_expectation(
            "@atomicLoad",
            "`.relaxed`, `.acquire`, or `.seq_cst` ordering",
            &args[1],
            diagnostics,
        );
        return (Type::Unknown, None, None);
    }
    (inner, None, None)
}

fn evaluate_atomic_store(
    span: Span,
    args: &[Expr],
    diagnostics: &mut Vec<Diagnostic>,
) -> (Type, Option<Value>, Option<Arc<ResolvedName>>) {
    if !expect_atomic_arg_count("@atomicStore", span, args, 3, diagnostics) {
        return (Type::Unknown, None, None);
    }
    let Some(inner) = atomic_pointee(&args[0], true, "@atomicStore", diagnostics) else {
        return (Type::Unknown, None, None);
    };
    if !types_compatible_with_value(&inner, &args[1].ty, args[1].const_value.as_ref()) {
        atomic_expectation(
            "@atomicStore",
            format!("a value of type `{}`", inner.display()),
            &args[1],
            diagnostics,
        );
        return (Type::Unknown, None, None);
    }
    let Some(order) = atomic_order(&args[2], "@atomicStore", diagnostics) else {
        return (Type::Unknown, None, None);
    };
    if matches!(order, MemoryOrder::Acquire | MemoryOrder::AcqRel) {
        atomic_expectation(
            "@atomicStore",
            "`.relaxed`, `.release`, or `.seq_cst` ordering",
            &args[2],
            diagnostics,
        );
        return (Type::Unknown, None, None);
    }
    (Type::Unit, None, None)
}

fn evaluate_atomic_update(
    kind: &BuiltinKind,
    span: Span,
    args: &[Expr],
    diagnostics: &mut Vec<Diagnostic>,
) -> (Type, Option<Value>, Option<Arc<ResolvedName>>) {
    let name = format!("@{}", kind.name());
    if !expect_atomic_arg_count(&name, span, args, 3, diagnostics) {
        return (Type::Unknown, None, None);
    }
    let Some(inner) = atomic_pointee(&args[0], true, &name, diagnostics) else {
        return (Type::Unknown, None, None);
    };
    if !atomic_update_type_supported(kind, &inner) {
        atomic_expectation(
            &name,
            "an atomic value type supported by this operation",
            &args[0],
            diagnostics,
        );
        return (Type::Unknown, None, None);
    }
    if !types_compatible_with_value(&inner, &args[1].ty, args[1].const_value.as_ref()) {
        atomic_expectation(
            &name,
            format!("a value of type `{}`", inner.display()),
            &args[1],
            diagnostics,
        );
        return (Type::Unknown, None, None);
    }
    if atomic_order(&args[2], &name, diagnostics).is_none() {
        return (Type::Unknown, None, None);
    }
    (inner, None, None)
}

fn atomic_update_type_supported(kind: &BuiltinKind, ty: &Type) -> bool {
    match kind {
        BuiltinKind::AtomicExchange => atomic_value_type_supported(ty),
        BuiltinKind::AtomicFetchAdd | BuiltinKind::AtomicFetchSub => is_atomic_integer(ty),
        BuiltinKind::AtomicFetchAnd | BuiltinKind::AtomicFetchOr | BuiltinKind::AtomicFetchXor => {
            is_atomic_integer(ty) || matches!(ty, Type::Bool)
        }
        _ => false,
    }
}

fn evaluate_atomic_compare_exchange(
    span: Span,
    args: &[Expr],
    diagnostics: &mut Vec<Diagnostic>,
) -> (Type, Option<Value>, Option<Arc<ResolvedName>>) {
    let name = "@atomicCompareExchange";
    if !expect_atomic_arg_count(name, span, args, 5, diagnostics) {
        return (Type::Unknown, None, None);
    }
    let Some(inner) = atomic_pointee(&args[0], true, name, diagnostics) else {
        return (Type::Unknown, None, None);
    };
    for value in &args[1..=2] {
        if !types_compatible_with_value(&inner, &value.ty, value.const_value.as_ref()) {
            atomic_expectation(
                name,
                format!("expected and desired values of type `{}`", inner.display()),
                value,
                diagnostics,
            );
            return (Type::Unknown, None, None);
        }
    }
    let Some(success) = atomic_order(&args[3], name, diagnostics) else {
        return (Type::Unknown, None, None);
    };
    let Some(failure) = atomic_order(&args[4], name, diagnostics) else {
        return (Type::Unknown, None, None);
    };
    if !valid_failure_order(success, failure) {
        atomic_expectation(
            name,
            "a failure ordering no stronger than success and without release semantics",
            &args[4],
            diagnostics,
        );
        return (Type::Unknown, None, None);
    }
    (inner, None, None)
}

fn expect_atomic_arg_count(
    name: &str,
    span: Span,
    args: &[Expr],
    expected: usize,
    diagnostics: &mut Vec<Diagnostic>,
) -> bool {
    if args.len() == expected {
        return true;
    }
    diagnostics.push(Diagnostic::builtin_argument_count_mismatch(
        name,
        format!("{expected} arguments"),
        Some(span),
    ));
    false
}

fn atomic_pointee(
    expr: &Expr,
    require_mutable: bool,
    name: &str,
    diagnostics: &mut Vec<Diagnostic>,
) -> Option<Type> {
    match &expr.ty {
        Type::Pointer {
            pointee, mutable, ..
        } if !require_mutable || *mutable => {
            if let Type::Atomic(inner) = pointee.as_ref() {
                Some(inner.as_ref().clone())
            } else {
                atomic_expectation(name, "a pointer to an atomic value", expr, diagnostics);
                None
            }
        }
        _ => {
            atomic_expectation(
                name,
                if require_mutable {
                    "a mutable pointer to an atomic value"
                } else {
                    "a pointer to an atomic value"
                },
                expr,
                diagnostics,
            );
            None
        }
    }
}

fn atomic_order(expr: &Expr, name: &str, diagnostics: &mut Vec<Diagnostic>) -> Option<MemoryOrder> {
    let Some(Value::MemoryOrder(order)) = expr.const_value.as_ref() else {
        atomic_expectation(
            name,
            "an explicit atomic memory ordering",
            expr,
            diagnostics,
        );
        return None;
    };
    Some(*order)
}

fn atomic_expectation(
    name: &str,
    expectation: impl Into<String>,
    expr: &Expr,
    diagnostics: &mut Vec<Diagnostic>,
) {
    diagnostics.push(Diagnostic::builtin_argument_expectation_mismatch(
        name,
        expectation,
        Some(expr.span),
    ));
}

fn atomic_value_type_supported(ty: &Type) -> bool {
    ty.supports_atomic_storage()
}

fn is_atomic_integer(ty: &Type) -> bool {
    matches!(
        ty,
        Type::I8 | Type::I16 | Type::I32 | Type::I64 | Type::U8 | Type::U16 | Type::U32 | Type::U64
    )
}

fn valid_failure_order(success: MemoryOrder, failure: MemoryOrder) -> bool {
    match failure {
        MemoryOrder::Release | MemoryOrder::AcqRel => false,
        MemoryOrder::Relaxed => true,
        MemoryOrder::Acquire => matches!(
            success,
            MemoryOrder::Acquire | MemoryOrder::AcqRel | MemoryOrder::SeqCst
        ),
        MemoryOrder::SeqCst => matches!(success, MemoryOrder::SeqCst),
    }
}

pub(crate) fn memory_order_for_member(name: &str) -> Option<MemoryOrder> {
    match name {
        "relaxed" => Some(MemoryOrder::Relaxed),
        "acquire" => Some(MemoryOrder::Acquire),
        "release" => Some(MemoryOrder::Release),
        "acq_rel" => Some(MemoryOrder::AcqRel),
        "seq_cst" => Some(MemoryOrder::SeqCst),
        _ => None,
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

fn evaluate_gc_receiver_builtin(
    name: &str,
    result: Type,
    value: Option<Value>,
    callee_span: Span,
    args: &[Expr],
    diagnostics: &mut Vec<Diagnostic>,
) -> (Type, Option<Value>, Option<Arc<ResolvedName>>) {
    if args.len() != 1 {
        diagnostics.push(Diagnostic::builtin_argument_count_mismatch(
            name,
            "no arguments",
            Some(callee_span),
        ));
        return (Type::Unknown, None, None);
    }
    if args[0].ty != Type::Gc {
        diagnostics.push(Diagnostic::builtin_argument_expectation_mismatch(
            name,
            "a `GC` receiver",
            Some(args[0].span),
        ));
        return (Type::Unknown, None, None);
    }
    (result, value, None)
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

fn evaluate_link_builtin(
    name: &str,
    callee_span: Span,
    args: &[Expr],
    diagnostics: &mut Vec<Diagnostic>,
) -> (Type, Option<Value>, Option<Arc<ResolvedName>>) {
    let Some(arg) = args.first() else {
        diagnostics.push(Diagnostic::builtin_argument_count_mismatch(
            name,
            "one string argument",
            Some(callee_span),
        ));
        return (Type::Unknown, None, None);
    };
    if !matches!(arg.kind, ExprKind::String(_)) {
        diagnostics.push(Diagnostic::builtin_argument_expectation_mismatch(
            name,
            "a string literal",
            Some(arg.span),
        ));
        return (Type::Unknown, None, None);
    }
    (Type::Link, None, None)
}

fn evaluate_extern_builtin(
    callee_span: Span,
    args: &[Expr],
    diagnostics: &mut Vec<Diagnostic>,
) -> (Type, Option<Value>, Option<Arc<ResolvedName>>) {
    if args.len() < 3 {
        diagnostics.push(Diagnostic::builtin_argument_count_mismatch(
            "@extern",
            "3 arguments plus explicit GC and callback-lifetime policies when applicable",
            Some(callee_span),
        ));
        return (Type::Unknown, None, None);
    }
    let Some(Value::Abi(abi)) = args[0].const_value.as_ref() else {
        diagnostics.push(Diagnostic::builtin_argument_expectation_mismatch(
            "@extern",
            "an `Abi` as its first argument",
            Some(args[0].span),
        ));
        return (Type::Unknown, None, None);
    };
    let ExprKind::String(symbol) = &args[1].kind else {
        diagnostics.push(Diagnostic::builtin_argument_expectation_mismatch(
            "@extern",
            "a string literal as its second argument",
            Some(args[1].span),
        ));
        return (Type::Unknown, None, None);
    };
    let Some(Value::Type(ty @ Type::Proc { .. })) = args[2].const_value.as_ref() else {
        diagnostics.push(Diagnostic::builtin_argument_expectation_mismatch(
            "@extern",
            "a proc type as its third argument",
            Some(args[2].span),
        ));
        return (Type::Unknown, None, None);
    };
    let Some((gc_mode, callback_bindings)) =
        evaluate_extern_boundary_modes(&args[3..], diagnostics)
    else {
        return (Type::Unknown, None, None);
    };
    if gc_mode == ExternGcMode::Safe && ty.uses_gc_managed_refs() {
        diagnostics.push(Diagnostic::builtin_argument_expectation_mismatch(
            "@extern",
            "a signature without GC-managed references; add `.gc_unsafe` for a call-borrowed native reference",
            Some(args[2].span),
        ));
        return (Type::Unknown, None, None);
    }
    if let Type::Proc { params, .. } = ty
        && params.iter().any(|param| {
            matches!(&param.ty, Type::Proc { .. })
                && !c_callback_signature_uses_only_abi_types(&param.ty)
        })
    {
        diagnostics.push(Diagnostic::builtin_argument_expectation_mismatch(
            "@extern",
            "C callback signatures containing only C ABI-compatible value types",
            Some(args[2].span),
        ));
        return (Type::Unknown, None, None);
    }
    if !super::ffi_boundaries::validate_callback_bindings(
        ty,
        &callback_bindings,
        args[2].span,
        diagnostics,
    ) {
        return (Type::Unknown, None, None);
    }
    (
        ty.clone(),
        Some(Value::ExternProc {
            abi: *abi,
            gc_mode,
            callback_bindings: callback_bindings.into(),
            symbol: symbol.clone(),
            ty: ty.clone(),
        }),
        None,
    )
}

fn evaluate_extern_boundary_modes(
    args: &[Expr],
    diagnostics: &mut Vec<Diagnostic>,
) -> Option<(ExternGcMode, Vec<crate::ExternCallbackBinding>)> {
    let mut gc_mode = ExternGcMode::Safe;
    let mut callback_bindings = Vec::new();
    for arg in args {
        match arg.const_value {
            Some(Value::ExternGcMode(ExternGcMode::UnsafeBorrow))
                if gc_mode == ExternGcMode::Safe =>
            {
                gc_mode = ExternGcMode::UnsafeBorrow;
            }
            Some(Value::ExternCallbackBinding(ref binding)) => {
                callback_bindings.push(binding.clone());
            }
            _ => {
                diagnostics.push(Diagnostic::builtin_argument_expectation_mismatch(
                    "@extern",
                    "`.gc_unsafe` at most once and callback policies from `@callbackBorrowed` or `@callbackRetained`",
                    Some(arg.span),
                ));
                return None;
            }
        }
    }
    Some((gc_mode, callback_bindings))
}

fn c_callback_signature_uses_only_abi_types(ty: &Type) -> bool {
    match ty {
        Type::Unit
        | Type::Bool
        | Type::I8
        | Type::I16
        | Type::I32
        | Type::I64
        | Type::U8
        | Type::U16
        | Type::U32
        | Type::U64
        | Type::Flags { .. }
        | Type::F32
        | Type::F64
        | Type::Pointer { .. }
        | Type::UnknownArray { .. }
        | Type::Aggregate(_) => true,
        Type::FixedArray { element, .. } => c_callback_signature_uses_only_abi_types(element),
        Type::Proc {
            params,
            return_type,
            c_variadic,
        } => {
            !*c_variadic
                && params
                    .iter()
                    .all(|param| c_callback_signature_uses_only_abi_types(&param.ty))
                && c_callback_signature_uses_only_abi_types(return_type)
        }
        _ => false,
    }
}

fn evaluate_cast_builtin(
    kind: &BuiltinKind,
    callee_span: Span,
    args: &[Expr],
    ctx: &ExprAnalysisCtx<'_>,
    diagnostics: &mut Vec<Diagnostic>,
) -> (Type, Option<Value>, Option<Arc<ResolvedName>>) {
    let name = kind.name();
    if args.len() != 2 {
        diagnostics.push(Diagnostic::builtin_argument_count_mismatch(
            format!("@{name}"),
            "2 arguments",
            Some(callee_span),
        ));
        return (Type::Unknown, None, None);
    }
    let Some(Value::Type(target_ty)) = args[0].const_value.as_ref() else {
        diagnostics.push(Diagnostic::builtin_argument_expectation_mismatch(
            format!("@{name}"),
            "a type as its first argument",
            Some(args[0].span),
        ));
        return (Type::Unknown, None, None);
    };
    let value = &args[1];
    if matches!(kind, BuiltinKind::PtrCast)
        && let Some(name) = opaque_cast_outside_owner(target_ty, &value.ty, ctx)
    {
        diagnostics.push(Diagnostic::opaque_operation(
            name,
            "pointer casts outside its defining module",
            Some(value.span),
        ));
        return (Type::Unknown, None, None);
    }
    let valid = match kind {
        BuiltinKind::IntCast => int_cast_allowed(target_ty, &value.ty, value.const_value.as_ref()),
        BuiltinKind::Truncate => truncate_allowed(target_ty, &value.ty),
        BuiltinKind::PtrCast => ptr_cast_allowed(target_ty, &value.ty),
        _ => {
            diagnostics.push(Diagnostic::compile_error(
                format!("compiler routed non-cast builtin `@{name}` to cast evaluation"),
                Some(callee_span),
            ));
            return (Type::Unknown, None, None);
        }
    };
    if !valid {
        diagnostics.push(Diagnostic::builtin_conversion_not_allowed(
            format!("@{name}"),
            value.ty.display(),
            target_ty.display(),
            Some(value.span),
        ));
        return (Type::Unknown, None, None);
    }
    (target_ty.clone(), None, None)
}

fn opaque_cast_outside_owner(
    target: &Type,
    actual: &Type,
    ctx: &ExprAnalysisCtx<'_>,
) -> Option<String> {
    [target, actual]
        .into_iter()
        .filter_map(|ty| match ty {
            Type::Pointer { pointee, .. }
            | Type::UnknownArray {
                element: pointee, ..
            } => match pointee.as_ref() {
                Type::Aggregate(aggregate) => Some(aggregate),
                _ => None,
            },
            _ => None,
        })
        .find_map(|aggregate| {
            let info = ctx.struct_table.get_aggregate(aggregate)?;
            (matches!(info.kind, AggregateKind::Opaque)
                && aggregate.module_key.as_ref() != Some(ctx.local_module))
            .then(|| aggregate.name.to_string())
        })
}

fn evaluate_mem_set_builtin(
    callee_span: Span,
    args: &[Expr],
    diagnostics: &mut Vec<Diagnostic>,
) -> (Type, Option<Value>, Option<Arc<ResolvedName>>) {
    if args.len() != 2 {
        diagnostics.push(Diagnostic::builtin_argument_count_mismatch(
            "@memSet",
            "2 arguments",
            Some(callee_span),
        ));
        return (Type::Unknown, None, None);
    }
    let dst = &args[0];
    let value = &args[1];
    let Type::Slice {
        element,
        mutable: true,
        ..
    } = &dst.ty
    else {
        let diagnostic = if matches!(dst.ty, Type::Slice { .. }) {
            Diagnostic::mem_set_destination_requires_mutable(Some(dst.span))
        } else {
            Diagnostic::mem_set_destination_requires_mutable_slice(dst.ty.display(), Some(dst.span))
        };
        diagnostics.push(diagnostic);
        return (Type::Unknown, None, None);
    };
    if value.ty != Type::Unknown
        && !types_compatible_with_value(element, &value.ty, value.const_value.as_ref())
    {
        diagnostics.push(Diagnostic::mem_set_value_type_mismatch(
            element.display(),
            value.ty.display(),
            Some(value.span),
        ));
        return (Type::Unknown, None, None);
    }
    (Type::Unit, None, None)
}

fn evaluate_allocator_free(
    callee_span: Span,
    args: &[Expr],
    diagnostics: &mut Vec<Diagnostic>,
) -> (Type, Option<Value>, Option<Arc<ResolvedName>>) {
    let Some(allocator_value) =
        builtin_allocator_argument("allocator.free", callee_span, args, 2, diagnostics)
    else {
        return (Type::Unknown, None, None);
    };
    let allocator = allocator_kind_from_value(allocator_value);
    if matches!(allocator, Some(kind) if !matches!(kind, AllocatorKind::C)) {
        diagnostics.push(Diagnostic::allocator_free_unsupported(
            AllocatorKind::C.display(),
            Some(args[0].span),
        ));
        return (Type::Unknown, None, None);
    }
    let value = &args[1];
    if let (Some(value_allocator), Some(allocator)) = (value.ty.allocator_kind(), allocator)
        && value_allocator != allocator
    {
        diagnostics.push(Diagnostic::allocator_value_mismatch(
            "allocator.free",
            allocator.display(),
            value_allocator.display(),
            Some(value.span),
        ));
        return (Type::Unknown, None, None);
    }
    if !matches!(value.ty, Type::Pointer { .. } | Type::Slice { .. }) {
        diagnostics.push(Diagnostic::allocator_free_requires_pointer_or_slice(Some(
            value.span,
        )));
        return (Type::Unknown, None, None);
    }
    (Type::Unit, None, None)
}

fn evaluate_this_builtin(
    callee_span: Span,
    args: &[Expr],
    ctx: &ExprAnalysisCtx<'_>,
    diagnostics: &mut Vec<Diagnostic>,
) -> (Type, Option<Value>, Option<Arc<ResolvedName>>) {
    if !args.is_empty() {
        diagnostics.push(Diagnostic::builtin_argument_count_mismatch(
            "@This",
            "no arguments",
            Some(callee_span),
        ));
        return (Type::Unknown, None, None);
    }
    let this_ty = ctx.heads.iter().find_map(|head| match head {
        DeclHead::Struct(item) if item.container_id == ctx.current_container_id => {
            Some(Type::Aggregate(AggregateType {
                decl_id: item.decl_id,
                module_key: Some(item.canonical_path.module.clone()),
                generated_identity: item.generated_identity.clone(),
                name: item.name.clone().into(),
            }))
        }
        _ => None,
    });
    match this_ty {
        Some(ty) => (Type::Type, Some(Value::Type(ty)), None),
        None if ctx.current_container_id == ContainerId(0) => (
            Type::Type,
            Some(Value::Type(Type::Module(CanonicalPath::new(
                ctx.local_module.clone(),
            )))),
            None,
        ),
        None => {
            diagnostics.push(Diagnostic::this_requires_type_container(Some(callee_span)));
            (Type::Unknown, None, None)
        }
    }
}

fn evaluate_import_builtin(
    callee_span: Span,
    args: &[Expr],
    ctx: &ExprAnalysisCtx<'_>,
    diagnostics: &mut Vec<Diagnostic>,
) -> (Type, Option<Value>, Option<Arc<ResolvedName>>) {
    let Some(arg) = args.first() else {
        diagnostics.push(Diagnostic::builtin_argument_count_mismatch(
            "@import",
            "one string argument",
            Some(callee_span),
        ));
        return (Type::Unknown, None, None);
    };
    let ExprKind::String(target) = &arg.kind else {
        diagnostics.push(Diagnostic::builtin_argument_expectation_mismatch(
            "@import",
            "a string literal",
            Some(arg.span),
        ));
        return (Type::Unknown, None, None);
    };
    let Some(module_key) = resolve_import_target(ctx.local_module, target, arg.span, diagnostics)
    else {
        return (Type::Unknown, None, None);
    };
    let module_id = if module_key == *ctx.local_module {
        ctx.local_module_id
    } else if let Some(module) = ctx.module_registry.get_by_module_key(&module_key) {
        module.module_id
    } else {
        diagnostics.push(Diagnostic::unknown_module(
            CanonicalPath::new(module_key).mangle(),
            Some(arg.span),
        ));
        return (Type::Unknown, None, None);
    };
    let canonical_path = CanonicalPath::new(module_key);
    (
        Type::Module(canonical_path.clone()),
        Some(Value::Type(Type::Module(canonical_path.clone()))),
        Some(Arc::new(ResolvedName {
            name: target.clone(),
            decl_id: None,
            definition_module: canonical_path.module.clone(),
            definition_module_id: module_id,
            definition_span: arg.span,
            kind: ResolvedKind::ContainerMember,
            canonical_path: Some(canonical_path),
        })),
    )
}

fn evaluate_mem_copy_builtin(
    kind: &BuiltinKind,
    callee_span: Span,
    args: &[Expr],
    diagnostics: &mut Vec<Diagnostic>,
) -> (Type, Option<Value>, Option<Arc<ResolvedName>>) {
    let name = kind.name();
    let expected_args = if matches!(kind, BuiltinKind::MemCopyN) {
        3
    } else {
        2
    };
    if args.len() != expected_args {
        diagnostics.push(Diagnostic::builtin_argument_count_mismatch(
            format!("@{name}"),
            format!("{expected_args} arguments"),
            Some(callee_span),
        ));
        return (Type::Unknown, None, None);
    }
    let dst = &args[0];
    let src = &args[1];
    let Type::Slice {
        element: dst_element,
        mutable: true,
        zero_terminated: dst_zero_terminated,
        gc_managed: dst_gc_managed,
        allocator: dst_allocator,
    } = &dst.ty
    else {
        let diagnostic = if matches!(dst.ty, Type::Slice { .. }) {
            Diagnostic::mem_copy_destination_requires_mutable(Some(dst.span))
        } else {
            Diagnostic::mem_copy_destination_requires_mutable_slice(
                dst.ty.display(),
                Some(dst.span),
            )
        };
        diagnostics.push(diagnostic);
        return (Type::Unknown, None, None);
    };
    let Type::Slice {
        element: src_element,
        zero_terminated: src_zero_terminated,
        gc_managed: src_gc_managed,
        allocator: src_allocator,
        ..
    } = &src.ty
    else {
        diagnostics.push(Diagnostic::mem_copy_source_requires_slice(
            src.ty.display(),
            Some(src.span),
        ));
        return (Type::Unknown, None, None);
    };
    if dst_zero_terminated != src_zero_terminated
        || dst_gc_managed != src_gc_managed
        || dst_allocator != src_allocator
        || dst_element.as_ref() != src_element.as_ref()
    {
        diagnostics.push(Diagnostic::mem_copy_slice_storage_mismatch(
            format!("@{name}"),
            dst.ty.display(),
            src.ty.display(),
            Some(callee_span),
        ));
        return (Type::Unknown, None, None);
    }
    if let Some(count) = args.get(2)
        && !validate_nonnegative_length("@memCopyN", "count", count, diagnostics)
    {
        return (Type::Unknown, None, None);
    }
    if let Some(diagnostic) = mem_copy_overlap_diagnostic(name, dst, src, args.get(2), callee_span)
    {
        diagnostics.push(diagnostic);
        return (Type::Unknown, None, None);
    }
    (Type::Unit, None, None)
}

fn evaluate_allocator_realloc(
    callee_span: Span,
    args: &[Expr],
    diagnostics: &mut Vec<Diagnostic>,
) -> (Type, Option<Value>, Option<Arc<ResolvedName>>) {
    let Some(allocator_value) =
        builtin_allocator_argument("allocator.realloc", callee_span, args, 3, diagnostics)
    else {
        return (Type::Unknown, None, None);
    };
    let allocator = allocator_kind_from_value(allocator_value);
    if let Some(allocator @ (AllocatorKind::Arena | AllocatorKind::Stack)) = allocator {
        diagnostics.push(Diagnostic::allocator_unsupported_operation(
            "allocator.realloc",
            allocator.display(),
            Some(args[0].span),
        ));
        return (Type::Unknown, None, None);
    }
    let value = &args[1];
    let Type::Slice {
        element,
        zero_terminated,
        mutable,
        gc_managed,
        allocator: value_allocator,
    } = &value.ty
    else {
        diagnostics.push(Diagnostic::builtin_argument_expectation_mismatch(
            "allocator.realloc",
            "a slice value",
            Some(value.span),
        ));
        return (Type::Unknown, None, None);
    };
    if let (Some(value_allocator), Some(allocator)) = (value_allocator, allocator)
        && *value_allocator != allocator
    {
        diagnostics.push(Diagnostic::allocator_value_mismatch(
            "allocator.realloc",
            allocator.display(),
            value_allocator.display(),
            Some(value.span),
        ));
        return (Type::Unknown, None, None);
    }
    if !validate_nonnegative_length("allocator.realloc", "length", &args[2], diagnostics) {
        return (Type::Unknown, None, None);
    }
    (
        Type::Slice {
            element: Arc::clone(element),
            zero_terminated: *zero_terminated,
            mutable: *mutable,
            gc_managed: *gc_managed,
            allocator,
        },
        None,
        None,
    )
}

fn evaluate_allocator_create(
    callee_span: Span,
    args: &[Expr],
    diagnostics: &mut Vec<Diagnostic>,
) -> (Type, Option<Value>, Option<Arc<ResolvedName>>) {
    let Some((allocator_value, element_ty)) =
        allocator_element_type("allocator.create", callee_span, args, 2, diagnostics)
    else {
        return (Type::Unknown, None, None);
    };
    (
        Type::Pointer {
            pointee: Arc::new(element_ty.clone()),
            mutable: true,
            gc_managed: matches!(
                allocator_value.const_value,
                Some(Value::Allocator(AllocatorKind::Gc))
            ),
            allocator: allocator_kind_from_value(allocator_value),
        },
        None,
        None,
    )
}

fn evaluate_allocator_alloc(
    callee_span: Span,
    args: &[Expr],
    diagnostics: &mut Vec<Diagnostic>,
) -> (Type, Option<Value>, Option<Arc<ResolvedName>>) {
    let Some((allocator_value, element_ty)) =
        allocator_element_type("allocator.alloc", callee_span, args, 3, diagnostics)
    else {
        return (Type::Unknown, None, None);
    };
    if !validate_nonnegative_length("allocator.alloc", "length", &args[2], diagnostics) {
        return (Type::Unknown, None, None);
    }
    (
        Type::Slice {
            element: Arc::new(element_ty.clone()),
            zero_terminated: false,
            mutable: true,
            gc_managed: matches!(
                allocator_value.const_value,
                Some(Value::Allocator(AllocatorKind::Gc))
            ),
            allocator: allocator_kind_from_value(allocator_value),
        },
        None,
        None,
    )
}

fn allocator_element_type<'a>(
    name: &str,
    callee_span: Span,
    args: &'a [Expr],
    expected_args: usize,
    diagnostics: &mut Vec<Diagnostic>,
) -> Option<(&'a Expr, &'a Type)> {
    let allocator =
        builtin_allocator_argument(name, callee_span, args, expected_args, diagnostics)?;
    let type_arg = &args[1];
    let Some(Value::Type(element_ty)) = type_arg.const_value.as_ref() else {
        diagnostics.push(Diagnostic::builtin_argument_expectation_mismatch(
            name,
            "a type as its first argument",
            Some(type_arg.span),
        ));
        return None;
    };
    if !gc_allocatable_type(element_ty) {
        diagnostics.push(Diagnostic::allocator_cannot_allocate_comptime_only(
            name,
            element_ty.display(),
            Some(type_arg.span),
        ));
        return None;
    }
    Some((allocator, element_ty))
}

fn validate_nonnegative_length(
    builtin: &str,
    argument: &str,
    value: &Expr,
    diagnostics: &mut Vec<Diagnostic>,
) -> bool {
    if !gc_length_argument_valid(value) {
        diagnostics.push(Diagnostic::builtin_integer_argument_type_mismatch(
            builtin,
            argument,
            value.ty.display(),
            Some(value.span),
        ));
        return false;
    }
    if matches!(value.const_value, Some(Value::Int(value)) if value < 0) {
        diagnostics.push(Diagnostic::builtin_integer_argument_negative(
            builtin,
            argument,
            Some(value.span),
        ));
        return false;
    }
    true
}

fn int_cast_allowed(target: &Type, actual: &Type, const_value: Option<&Value>) -> bool {
    if !is_integer_type(target) || !is_integer_type(actual) {
        return false;
    }
    if let Some(Value::Int(value)) = const_value {
        return int_value_fits_type(*value, target);
    }
    true
}

fn truncate_allowed(target: &Type, actual: &Type) -> bool {
    let Some(target_bits) = int_type_bits(target) else {
        return false;
    };
    let Some(actual_bits) = int_type_bits(actual) else {
        return false;
    };
    target_bits < actual_bits
}

fn ptr_cast_allowed(target: &Type, actual: &Type) -> bool {
    if target == actual {
        return true;
    }
    match (target, actual) {
        (
            Type::Pointer {
                pointee: expected_pointee,
                mutable: expected_mutable,
                gc_managed: expected_gc_managed,
                allocator: expected_allocator,
            },
            Type::Pointer {
                pointee: actual_pointee,
                mutable: actual_mutable,
                gc_managed: actual_gc_managed,
                allocator: actual_allocator,
            },
        ) => {
            (!*expected_mutable || *actual_mutable)
                && expected_gc_managed == actual_gc_managed
                && allocator_precision_can_erase(*expected_allocator, *actual_allocator)
                && (types_compatible_with_value(expected_pointee, actual_pointee, None)
                    || matches!(expected_pointee.as_ref(), Type::U8)
                    || matches!(actual_pointee.as_ref(), Type::U8))
        }
        (
            Type::UnknownArray {
                element: expected_element,
                zero_terminated: false,
                mutable: expected_mutable,
                gc_managed: expected_gc_managed,
                allocator: expected_allocator,
            },
            Type::Pointer {
                pointee: actual_element,
                mutable: actual_mutable,
                gc_managed: actual_gc_managed,
                allocator: actual_allocator,
            },
        )
        | (
            Type::Pointer {
                pointee: expected_element,
                mutable: expected_mutable,
                gc_managed: expected_gc_managed,
                allocator: expected_allocator,
            },
            Type::UnknownArray {
                element: actual_element,
                zero_terminated: false,
                mutable: actual_mutable,
                gc_managed: actual_gc_managed,
                allocator: actual_allocator,
            },
        ) => {
            (!*expected_mutable || *actual_mutable)
                && expected_gc_managed == actual_gc_managed
                && allocator_precision_can_erase(*expected_allocator, *actual_allocator)
                && (types_compatible_with_value(expected_element, actual_element, None)
                    || matches!(expected_element.as_ref(), Type::U8)
                    || matches!(actual_element.as_ref(), Type::U8))
        }
        (
            Type::UnknownArray {
                element: expected_element,
                zero_terminated: expected_zero_terminated,
                mutable: expected_mutable,
                gc_managed: expected_gc_managed,
                allocator: expected_allocator,
            },
            Type::Slice {
                element: actual_element,
                zero_terminated: actual_zero_terminated,
                mutable: actual_mutable,
                gc_managed: actual_gc_managed,
                allocator: actual_allocator,
            },
        ) => {
            expected_zero_terminated == actual_zero_terminated
                && (!*expected_mutable || *actual_mutable)
                && expected_gc_managed == actual_gc_managed
                && allocator_precision_can_erase(*expected_allocator, *actual_allocator)
                && types_compatible_with_value(expected_element, actual_element, None)
        }
        _ => false,
    }
}

fn is_integer_type(ty: &Type) -> bool {
    int_type_bits(ty).is_some()
}

fn int_type_bits(ty: &Type) -> Option<u32> {
    match ty {
        Type::I8 | Type::U8 => Some(8),
        Type::I16 | Type::U16 => Some(16),
        Type::I32 | Type::U32 => Some(32),
        Type::I64 | Type::U64 | Type::ConstInt => Some(64),
        _ => None,
    }
}

fn int_value_fits_type(value: i64, ty: &Type) -> bool {
    match ty {
        Type::I8 => i8::try_from(value).is_ok(),
        Type::I16 => i16::try_from(value).is_ok(),
        Type::I32 => i32::try_from(value).is_ok(),
        Type::I64 | Type::ConstInt => true,
        Type::U8 => u8::try_from(value).is_ok(),
        Type::U16 => u16::try_from(value).is_ok(),
        Type::U32 => u32::try_from(value).is_ok(),
        Type::U64 => value >= 0,
        _ => false,
    }
}

fn allocator_precision_can_erase(
    target: Option<AllocatorKind>,
    actual: Option<AllocatorKind>,
) -> bool {
    target == actual || target.is_none() && actual.is_some()
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct SliceAliasView {
    root: String,
    start: Option<i64>,
    end: Option<i64>,
}

fn mem_copy_overlap_diagnostic(
    name: &str,
    dst: &Expr,
    src: &Expr,
    count: Option<&Expr>,
    callee_span: Span,
) -> Option<Diagnostic> {
    let mut dst_view = slice_alias_view(dst)?;
    let mut src_view = slice_alias_view(src)?;
    if dst_view.root != src_view.root {
        return None;
    }

    if let Some(count) = count.and_then(const_int_value) {
        if count == 0 {
            return None;
        }
        dst_view = view_window_with_count(dst_view, count);
        src_view = view_window_with_count(src_view, count);
    }

    let overlaps = if dst_view == src_view {
        true
    } else {
        known_ranges_overlap(&dst_view, &src_view).unwrap_or(false)
    };
    if !overlaps {
        return None;
    }

    Some(Diagnostic::mem_copy_overlap(
        format!("@{name}"),
        Some(if src.span == Span::new(0, 0) {
            callee_span
        } else {
            src.span
        }),
    ))
}

fn slice_alias_view(expr: &Expr) -> Option<SliceAliasView> {
    match &expr.kind {
        ExprKind::Name(name) => Some(SliceAliasView {
            root: name.clone(),
            start: Some(0),
            end: None,
        }),
        ExprKind::Field(base, field) => {
            let base = slice_alias_view(base)?;
            if base.start != Some(0) || base.end.is_some() {
                return None;
            }
            Some(SliceAliasView {
                root: format!("{}.{}", base.root, field),
                start: Some(0),
                end: None,
            })
        }
        ExprKind::SliceRange { base, start, end } => {
            let base = slice_alias_view(base)?;
            let base_start = base.start?;
            let start = const_int_value(start)?;
            let start = base_start.checked_add(start)?;
            let end = match end {
                Some(end) => Some(base_start.checked_add(const_int_value(end)?)?),
                None => base.end,
            };
            Some(SliceAliasView {
                root: base.root,
                start: Some(start),
                end,
            })
        }
        _ => None,
    }
}

fn const_int_value(expr: &Expr) -> Option<i64> {
    match expr.const_value {
        Some(Value::Int(value)) => Some(value),
        _ => None,
    }
}

fn view_window_with_count(mut view: SliceAliasView, count: i64) -> SliceAliasView {
    if let Some(start) = view.start {
        view.end = start.checked_add(count);
    }
    view
}

fn known_ranges_overlap(left: &SliceAliasView, right: &SliceAliasView) -> Option<bool> {
    let left_start = left.start?;
    let left_end = left.end?;
    let right_start = right.start?;
    let right_end = right.end?;
    Some(left_start < right_end && right_start < left_end)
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
        (Type::Gc, "allocator") => Some(syntax::BuiltinKind::GcAllocator),
        (Type::Gc, "collect") => Some(syntax::BuiltinKind::GcCollect),
        (Type::Gc, "spawn") => Some(syntax::BuiltinKind::GcSpawn),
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

pub(crate) fn target_kind_for_member(name: &str) -> Option<TargetKindValue> {
    match name {
        "native" => Some(TargetKindValue::Native),
        "javascript" => Some(TargetKindValue::JavaScript),
        _ => None,
    }
}

pub(crate) fn target_arch_for_member(name: &str) -> Option<TargetArchValue> {
    match name {
        "x86_64" => Some(TargetArchValue::X86_64),
        "aarch64" => Some(TargetArchValue::Aarch64),
        _ => None,
    }
}

pub(crate) fn target_os_for_member(name: &str) -> Option<TargetOsValue> {
    match name {
        "linux" => Some(TargetOsValue::Linux),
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

pub(crate) fn gc_length_argument_valid(expr: &Expr) -> bool {
    matches!(
        expr.ty,
        Type::I8
            | Type::I16
            | Type::I32
            | Type::I64
            | Type::U8
            | Type::U16
            | Type::U32
            | Type::U64
            | Type::ConstInt
            | Type::ConstFloat
            | Type::Unknown
    )
}
