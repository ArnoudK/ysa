use super::*;

pub(crate) fn evaluate_builtin_call(
    callee: &Expr,
    args: &[Expr],
    current_module: &ModuleKey,
    current_container_id: ContainerId,
    heads: &[&DeclHead],
    _module_registry: &ModuleRegistry,
    diagnostics: &mut Vec<Diagnostic>,
) -> (Type, Option<Value>, Option<Arc<ResolvedName>>) {
    match &callee.kind {
        ExprKind::Builtin(name) if name == "withGC" => {
            if !args.is_empty() {
                diagnostics.push(Diagnostic::error(
                    "@withGC expects no arguments",
                    Some(callee.span),
                ));
                return (Type::Unknown, None, None);
            }
            (Type::Unit, None, None)
        }
        ExprKind::Builtin(name) if name == "createGC" => {
            if !args.is_empty() {
                diagnostics.push(Diagnostic::error(
                    "@createGC expects no arguments",
                    Some(callee.span),
                ));
                return (Type::Unknown, None, None);
            }
            (Type::Gc, None, None)
        }
        ExprKind::Builtin(name) if name == "allocator" => {
            if args.len() != 1 {
                diagnostics.push(Diagnostic::error(
                    "@allocator expects 1 argument",
                    Some(callee.span),
                ));
                return (Type::Unknown, None, None);
            }
            if args[0].ty != Type::Gc {
                diagnostics.push(Diagnostic::error(
                    "@allocator expects a `GC` argument",
                    Some(args[0].span),
                ));
                return (Type::Unknown, None, None);
            }
            (Type::Allocator, Some(Value::Allocator(AllocatorKind::Gc)), None)
        }
        ExprKind::Builtin(name) if name == "create" => {
            let Some(allocator_value) =
                builtin_allocator_argument("@create", callee.span, args, 2, diagnostics)
            else {
                return (Type::Unknown, None, None);
            };
            let type_arg = &args[1];
            let Some(Value::Type(element_ty)) = type_arg.const_value.as_ref() else {
                diagnostics.push(Diagnostic::error(
                    "@create expects a type as its second argument",
                    Some(type_arg.span),
                ));
                return (Type::Unknown, None, None);
            };
            if !gc_allocatable_type(element_ty) {
                diagnostics.push(Diagnostic::error(
                    format!(
                        "@create cannot allocate compile-time-only `{}`",
                        element_ty.display()
                    ),
                    Some(type_arg.span),
                ));
                return (Type::Unknown, None, None);
            }
            (
                Type::Pointer {
                    pointee: Arc::new(element_ty.clone()),
                    mutable: true,
                    gc_managed: matches!(allocator_value.const_value, Some(Value::Allocator(AllocatorKind::Gc))),
                    allocator: allocator_kind_from_value(allocator_value),
                },
                None,
                None,
            )
        }
        ExprKind::Builtin(name) if name == "alloc" => {
            let Some(allocator_value) =
                builtin_allocator_argument("@alloc", callee.span, args, 3, diagnostics)
            else {
                return (Type::Unknown, None, None);
            };
            let type_arg = &args[1];
            let Some(Value::Type(element_ty)) = type_arg.const_value.as_ref() else {
                diagnostics.push(Diagnostic::error(
                    "@alloc expects a type as its second argument",
                    Some(type_arg.span),
                ));
                return (Type::Unknown, None, None);
            };
            if !gc_allocatable_type(element_ty) {
                diagnostics.push(Diagnostic::error(
                    format!(
                        "@alloc cannot allocate compile-time-only `{}`",
                        element_ty.display()
                    ),
                    Some(type_arg.span),
                ));
                return (Type::Unknown, None, None);
            }
            let length = &args[2];
            if !gc_length_argument_valid(length) {
                diagnostics.push(Diagnostic::error(
                    format!(
                        "@alloc length expects an integer value, got `{}`",
                        length.ty.display()
                    ),
                    Some(length.span),
                ));
                return (Type::Unknown, None, None);
            }
            if matches!(length.const_value, Some(Value::Int(value)) if value < 0) {
                diagnostics.push(Diagnostic::error(
                    "@alloc length cannot be negative",
                    Some(length.span),
                ));
                return (Type::Unknown, None, None);
            }
            (
                Type::Slice {
                    element: Arc::new(element_ty.clone()),
                    zero_terminated: false,
                    mutable: true,
                    gc_managed: matches!(allocator_value.const_value, Some(Value::Allocator(AllocatorKind::Gc))),
                    allocator: allocator_kind_from_value(allocator_value),
                },
                None,
                None,
            )
        }
        ExprKind::Builtin(name) if name == "collect" => {
            if args.len() != 1 {
                diagnostics.push(Diagnostic::error(
                    "@collect expects 1 argument",
                    Some(callee.span),
                ));
                return (Type::Unknown, None, None);
            }
            if args[0].ty != Type::Gc {
                diagnostics.push(Diagnostic::error(
                    "@collect expects a `GC` argument",
                    Some(args[0].span),
                ));
                return (Type::Unknown, None, None);
            }
            (Type::Usize, None, None)
        }
        ExprKind::Builtin(name) if name == "realloc" => {
            let Some(allocator_value) =
                builtin_allocator_argument("@realloc", callee.span, args, 3, diagnostics)
            else {
                return (Type::Unknown, None, None);
            };
            let allocator = allocator_kind_from_value(allocator_value);
            if matches!(allocator, Some(AllocatorKind::Arena | AllocatorKind::Stack)) {
                diagnostics.push(Diagnostic::error(
                    format!(
                        "@realloc currently does not support `{}`",
                        allocator.expect("allocator kind checked above").display()
                    ),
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
                diagnostics.push(Diagnostic::error(
                    "@realloc expects a slice value as its second argument",
                    Some(value.span),
                ));
                return (Type::Unknown, None, None);
            };
            if let (Some(value_allocator), Some(allocator)) = (value_allocator, allocator)
                && *value_allocator != allocator
            {
                diagnostics.push(Diagnostic::error(
                    format!(
                        "@realloc({}, ...) does not match value allocated with `{}`",
                        allocator.display(),
                        value_allocator.display()
                    ),
                    Some(value.span),
                ));
                return (Type::Unknown, None, None);
            }
            let length = &args[2];
            if !gc_length_argument_valid(length) {
                diagnostics.push(Diagnostic::error(
                    format!(
                        "@realloc length expects an integer value, got `{}`",
                        length.ty.display()
                    ),
                    Some(length.span),
                ));
                return (Type::Unknown, None, None);
            }
            if matches!(length.const_value, Some(Value::Int(value)) if value < 0) {
                diagnostics.push(Diagnostic::error(
                    "@realloc length cannot be negative",
                    Some(length.span),
                ));
                return (Type::Unknown, None, None);
            }
            (
                Type::Slice {
                    element: element.clone(),
                    zero_terminated: *zero_terminated,
                    mutable: *mutable,
                    gc_managed: *gc_managed,
                    allocator,
                },
                None,
                None,
            )
        }
        ExprKind::Builtin(name) if name == "free" => {
            let Some(allocator_value) =
                builtin_allocator_argument("@free", callee.span, args, 2, diagnostics)
            else {
                return (Type::Unknown, None, None);
            };
            let allocator = allocator_kind_from_value(allocator_value);
            if matches!(allocator, Some(kind) if !matches!(kind, AllocatorKind::C)) {
                diagnostics.push(Diagnostic::error(
                    format!(
                        "@free currently only supports `{}`",
                        AllocatorKind::C.display()
                    ),
                    Some(args[0].span),
                ));
                return (Type::Unknown, None, None);
            }
            let value = &args[1];
            if let (Some(value_allocator), Some(allocator)) = (value.ty.allocator_kind(), allocator)
                && value_allocator != allocator
            {
                diagnostics.push(Diagnostic::error(
                    format!(
                        "@free({}, ...) does not match value allocated with `{}`",
                        allocator.display(),
                        value_allocator.display()
                    ),
                    Some(value.span),
                ));
                return (Type::Unknown, None, None);
            }
            if !matches!(value.ty, Type::Pointer { .. } | Type::Slice { .. }) {
                diagnostics.push(Diagnostic::error(
                    "@free expects a pointer or slice value",
                    Some(value.span),
                ));
                return (Type::Unknown, None, None);
            }
            (Type::Unit, None, None)
        }
        ExprKind::Builtin(name) if name == "extern" => {
            if args.len() != 3 {
                diagnostics.push(Diagnostic::error(
                    "@extern expects 3 arguments",
                    Some(callee.span),
                ));
                return (Type::Unknown, None, None);
            }
            let Some(Value::Abi(abi)) = args[0].const_value.as_ref() else {
                diagnostics.push(Diagnostic::error(
                    "@extern expects an `Abi` as its first argument",
                    Some(args[0].span),
                ));
                return (Type::Unknown, None, None);
            };
            let ExprKind::String(symbol) = &args[1].kind else {
                diagnostics.push(Diagnostic::error(
                    "@extern expects a string literal as its second argument",
                    Some(args[1].span),
                ));
                return (Type::Unknown, None, None);
            };
            let Some(Value::Type(ty)) = args[2].const_value.as_ref() else {
                diagnostics.push(Diagnostic::error(
                    "@extern expects a proc type as its third argument",
                    Some(args[2].span),
                ));
                return (Type::Unknown, None, None);
            };
            let Type::Proc { .. } = ty else {
                diagnostics.push(Diagnostic::error(
                    "@extern expects a proc type as its third argument",
                    Some(args[2].span),
                ));
                return (Type::Unknown, None, None);
            };
            (
                ty.clone(),
                Some(Value::ExternProc {
                    abi: *abi,
                    symbol: symbol.clone(),
                    ty: ty.clone(),
                }),
                None,
            )
        }
        ExprKind::Builtin(name) if name == "target" => {
            if !args.is_empty() {
                diagnostics.push(Diagnostic::error(
                    "@target expects no arguments",
                    Some(callee.span),
                ));
                return (Type::Unknown, None, None);
            }
            (Type::Target, None, None)
        }
        ExprKind::Builtin(name) if name == "systemLibrary" => {
            let Some(arg) = args.first() else {
                diagnostics.push(Diagnostic::error(
                    "@systemLibrary expects one string argument",
                    Some(callee.span),
                ));
                return (Type::Unknown, None, None);
            };
            if !matches!(arg.kind, ExprKind::String(_)) {
                diagnostics.push(Diagnostic::error(
                    "@systemLibrary expects a string literal",
                    Some(arg.span),
                ));
                return (Type::Unknown, None, None);
            }
            (Type::Link, None, None)
        }
        ExprKind::Builtin(name) if name == "jsModule" => {
            let Some(arg) = args.first() else {
                diagnostics.push(Diagnostic::error(
                    "@jsModule expects one string argument",
                    Some(callee.span),
                ));
                return (Type::Unknown, None, None);
            };
            if !matches!(arg.kind, ExprKind::String(_)) {
                diagnostics.push(Diagnostic::error(
                    "@jsModule expects a string literal",
                    Some(arg.span),
                ));
                return (Type::Unknown, None, None);
            }
            (Type::Link, None, None)
        }
        ExprKind::Builtin(name) if name == "linkSet" => {
            for arg in args {
                if !matches!(arg.ty, Type::Link | Type::LinkSet | Type::Unknown) {
                    diagnostics.push(Diagnostic::error(
                        format!(
                            "@linkSet expects `Link` or `LinkSet` arguments, got `{}`",
                            arg.ty.display()
                        ),
                        Some(arg.span),
                    ));
                    return (Type::Unknown, None, None);
                }
            }
            (Type::LinkSet, None, None)
        }
        ExprKind::Builtin(name) if name == "This" => {
            if !args.is_empty() {
                diagnostics.push(Diagnostic::error(
                    "@This expects no arguments",
                    Some(callee.span),
                ));
                return (Type::Unknown, None, None);
            }
            let this_ty = heads.iter().find_map(|head| match head {
                DeclHead::Struct(item) if item.container_id == current_container_id => {
                    Some(Type::Aggregate(AggregateType {
                        decl_id: item.decl_id,
                        module_key: Some(item.canonical_path.module.clone()),
                        name: item.name.clone(),
                    }))
                }
                DeclHead::Const(_) => None,
                _ => None,
            });
            match this_ty {
                Some(ty) => (Type::Type, Some(Value::Type(ty)), None),
                None if current_container_id == ContainerId(0) => (
                    Type::Type,
                    Some(Value::Type(Type::Module(CanonicalPath::new(
                        current_module.clone(),
                    )))),
                    None,
                ),
                None => {
                    diagnostics.push(Diagnostic::error(
                        "`@This()` is only valid inside a type container",
                        Some(callee.span),
                    ));
                    (Type::Unknown, None, None)
                }
            }
        }
        ExprKind::Builtin(name) if name == "import" => {
            let Some(arg) = args.first() else {
                diagnostics.push(Diagnostic::error(
                    "@import expects one string argument",
                    Some(callee.span),
                ));
                return (Type::Unknown, None, None);
            };
            let ExprKind::String(target) = &arg.kind else {
                diagnostics.push(Diagnostic::error(
                    "@import expects a string literal",
                    Some(arg.span),
                ));
                return (Type::Unknown, None, None);
            };
            let Some(module_key) =
                resolve_import_target(current_module, target, arg.span, diagnostics)
            else {
                return (Type::Unknown, None, None);
            };
            let canonical_path = CanonicalPath::new(module_key);
            (
                Type::Module(canonical_path.clone()),
                Some(Value::Type(Type::Module(canonical_path.clone()))),
                Some(Arc::new(ResolvedName {
                    name: target.clone(),
                    definition_module: canonical_path.module.clone(),
                    definition_span: arg.span,
                    kind: ResolvedKind::ContainerMember,
                    canonical_path: Some(canonical_path),
                })),
            )
        }
        _ => (Type::Unknown, None, None),
    }
}

pub(crate) fn builtin_allocator_argument<'a>(
    builtin_name: &str,
    builtin_span: Span,
    args: &'a [Expr],
    explicit_len: usize,
    diagnostics: &mut Vec<Diagnostic>,
) -> Option<&'a Expr> {
    if args.len() != explicit_len {
        diagnostics.push(Diagnostic::error(
            format!("{builtin_name} expects {explicit_len} arguments"),
            Some(builtin_span),
        ));
        return None;
    }
    let allocator_value = &args[0];
    if allocator_value.ty != Type::Allocator {
        diagnostics.push(Diagnostic::error(
            format!("{builtin_name} expects an `Allocator` as its first argument"),
            Some(allocator_value.span),
        ));
        return None;
    }
    Some(allocator_value)
}

pub(crate) fn builtin_method_name_for_receiver(ty: &Type, name: &str) -> Option<&'static str> {
    match (ty, name) {
        (Type::Allocator, "create") => Some("create"),
        (Type::Allocator, "alloc") => Some("alloc"),
        (Type::Allocator, "realloc") => Some("realloc"),
        (Type::Allocator, "free") => Some("free"),
        (Type::Gc, "allocator") => Some("allocator"),
        (Type::Gc, "collect") => Some("collect"),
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
        "gc_alloc" => Some(AllocatorKind::Gc),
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
            | Type::Isize
            | Type::Usize
            | Type::ConstInt
            | Type::ConstFloat
            | Type::Unknown
    )
}
