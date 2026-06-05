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
    use syntax::BuiltinKind;

    match &callee.kind {
        ExprKind::Builtin(BuiltinKind::WithGc) => {
            if !args.is_empty() {
                diagnostics.push(Diagnostic::error(
                    "@withGC expects no arguments",
                    Some(callee.span),
                ));
                return (Type::Unknown, None, None);
            }
            (Type::Unit, None, None)
        }
        ExprKind::Builtin(BuiltinKind::CreateGc) => {
            if !args.is_empty() {
                diagnostics.push(Diagnostic::error(
                    "@createGC expects no arguments",
                    Some(callee.span),
                ));
                return (Type::Unknown, None, None);
            }
            (Type::Gc, None, None)
        }
        ExprKind::Builtin(BuiltinKind::GcAllocator) => {
            if args.len() != 1 {
                diagnostics.push(Diagnostic::error(
                    "gc.allocator expects no arguments",
                    Some(callee.span),
                ));
                return (Type::Unknown, None, None);
            }
            if args[0].ty != Type::Gc {
                diagnostics.push(Diagnostic::error(
                    "gc.allocator expects a `GC` receiver",
                    Some(args[0].span),
                ));
                return (Type::Unknown, None, None);
            }
            (
                Type::Allocator,
                Some(Value::Allocator(AllocatorKind::Gc)),
                None,
            )
        }
        ExprKind::Builtin(BuiltinKind::CreateAlloc) => {
            if args.len() != 1 {
                diagnostics.push(Diagnostic::error(
                    "@createAlloc expects 1 argument",
                    Some(callee.span),
                ));
                return (Type::Unknown, None, None);
            }
            let Some(Value::Allocator(allocator)) = args[0].const_value.as_ref() else {
                diagnostics.push(Diagnostic::error(
                    "@createAlloc expects an allocator policy",
                    Some(args[0].span),
                ));
                return (Type::Unknown, None, None);
            };
            if matches!(allocator, AllocatorKind::Gc) {
                diagnostics.push(Diagnostic::error(
                    "@createAlloc cannot create a GC allocator; use `gc.allocator()`",
                    Some(args[0].span),
                ));
                return (Type::Unknown, None, None);
            }
            (Type::Allocator, Some(Value::Allocator(*allocator)), None)
        }
        ExprKind::Builtin(BuiltinKind::Null) => {
            if args.len() != 1 {
                diagnostics.push(Diagnostic::error(
                    "@null expects 1 type argument",
                    Some(callee.span),
                ));
                return (Type::Unknown, None, None);
            }
            let Some(Value::Type(target_ty)) = args[0].const_value.as_ref() else {
                diagnostics.push(Diagnostic::error(
                    "@null expects a pointer type",
                    Some(args[0].span),
                ));
                return (Type::Unknown, None, None);
            };
            if !matches!(target_ty, Type::Pointer { .. } | Type::UnknownArray { .. }) {
                diagnostics.push(Diagnostic::error(
                    format!(
                        "@null expects a pointer type but got `{}`",
                        target_ty.display()
                    ),
                    Some(args[0].span),
                ));
                return (Type::Unknown, None, None);
            }
            (
                target_ty.clone(),
                Some(Value::Null(target_ty.clone())),
                None,
            )
        }
        ExprKind::Builtin(BuiltinKind::CompileError) => {
            if args.len() != 1 {
                diagnostics.push(Diagnostic::error(
                    "@compileError expects one string argument",
                    Some(callee.span),
                ));
                return (Type::Unknown, None, None);
            }
            if args[0].ty != Type::String {
                diagnostics.push(Diagnostic::error(
                    "@compileError expects a string argument",
                    Some(args[0].span),
                ));
                return (Type::Unknown, None, None);
            }
            (Type::Unknown, None, None)
        }
        ExprKind::Builtin(
            kind @ (BuiltinKind::IntCast | BuiltinKind::Truncate | BuiltinKind::PtrCast),
        ) => {
            let name = kind.name();
            if args.len() != 2 {
                diagnostics.push(Diagnostic::error(
                    format!("@{name} expects 2 arguments"),
                    Some(callee.span),
                ));
                return (Type::Unknown, None, None);
            }
            let Some(Value::Type(target_ty)) = args[0].const_value.as_ref() else {
                diagnostics.push(Diagnostic::error(
                    format!("@{name} expects a type as its first argument"),
                    Some(args[0].span),
                ));
                return (Type::Unknown, None, None);
            };
            let value = &args[1];
            let valid = match kind {
                BuiltinKind::IntCast => {
                    int_cast_allowed(target_ty, &value.ty, value.const_value.as_ref())
                }
                BuiltinKind::Truncate => truncate_allowed(target_ty, &value.ty),
                BuiltinKind::PtrCast => ptr_cast_allowed(target_ty, &value.ty),
                _ => unreachable!("matched cast builtin"),
            };
            if !valid {
                diagnostics.push(Diagnostic::error(
                    format!(
                        "@{name} cannot convert `{}` to `{}`",
                        value.ty.display(),
                        target_ty.display()
                    ),
                    Some(value.span),
                ));
                return (Type::Unknown, None, None);
            }
            (target_ty.clone(), None, None)
        }
        ExprKind::Builtin(kind @ (BuiltinKind::MemCopy | BuiltinKind::MemCopyN)) => {
            let name = kind.name();
            let expected_args = if matches!(kind, BuiltinKind::MemCopyN) {
                3
            } else {
                2
            };
            if args.len() != expected_args {
                diagnostics.push(Diagnostic::error(
                    format!("@{name} expects {expected_args} arguments"),
                    Some(callee.span),
                ));
                return (Type::Unknown, None, None);
            }
            let dst = &args[0];
            let src = &args[1];
            let Type::Slice {
                element: dst_element,
                mutable: dst_mutable,
                zero_terminated: dst_zero_terminated,
                gc_managed: dst_gc_managed,
                allocator: dst_allocator,
            } = &dst.ty
            else {
                diagnostics.push(Diagnostic::error(
                    format!(
                        "@memCopy destination must be a mutable slice, got `{}`",
                        dst.ty.display()
                    ),
                    Some(dst.span),
                ));
                return (Type::Unknown, None, None);
            };
            if !dst_mutable {
                diagnostics.push(Diagnostic::error(
                    "@memCopy destination must be mutable",
                    Some(dst.span),
                ));
                return (Type::Unknown, None, None);
            }
            let Type::Slice {
                element: src_element,
                zero_terminated: src_zero_terminated,
                gc_managed: src_gc_managed,
                allocator: src_allocator,
                mutable: _,
            } = &src.ty
            else {
                diagnostics.push(Diagnostic::error(
                    format!(
                        "@memCopy source must be a slice, got `{}`",
                        src.ty.display()
                    ),
                    Some(src.span),
                ));
                return (Type::Unknown, None, None);
            };
            if dst_zero_terminated != src_zero_terminated
                || dst_gc_managed != src_gc_managed
                || dst_allocator != src_allocator
                || dst_element.as_ref() != src_element.as_ref()
            {
                diagnostics.push(Diagnostic::error(
                    format!(
                        "@{name} requires matching slice storage types, got `{}` and `{}`",
                        dst.ty.display(),
                        src.ty.display()
                    ),
                    Some(callee.span),
                ));
                return (Type::Unknown, None, None);
            }
            if matches!(kind, BuiltinKind::MemCopyN) {
                let count = &args[2];
                if !gc_length_argument_valid(count) {
                    diagnostics.push(Diagnostic::error(
                        format!(
                            "@memCopyN count expects an integer value, got `{}`",
                            count.ty.display()
                        ),
                        Some(count.span),
                    ));
                    return (Type::Unknown, None, None);
                }
                if matches!(count.const_value, Some(Value::Int(value)) if value < 0) {
                    diagnostics.push(Diagnostic::error(
                        "@memCopyN count cannot be negative",
                        Some(count.span),
                    ));
                    return (Type::Unknown, None, None);
                }
            }
            if let Some(diagnostic) =
                mem_copy_overlap_diagnostic(name, dst, src, args.get(2), callee.span)
            {
                diagnostics.push(diagnostic);
                return (Type::Unknown, None, None);
            }
            (Type::Unit, None, None)
        }
        ExprKind::Builtin(BuiltinKind::MemSet) => {
            if args.len() != 2 {
                diagnostics.push(Diagnostic::error(
                    "@memSet expects 2 arguments",
                    Some(callee.span),
                ));
                return (Type::Unknown, None, None);
            }
            let dst = &args[0];
            let value = &args[1];
            let Type::Slice {
                element, mutable, ..
            } = &dst.ty
            else {
                diagnostics.push(Diagnostic::error(
                    format!(
                        "@memSet destination must be a mutable slice, got `{}`",
                        dst.ty.display()
                    ),
                    Some(dst.span),
                ));
                return (Type::Unknown, None, None);
            };
            if !mutable {
                diagnostics.push(Diagnostic::error(
                    "@memSet destination must be mutable",
                    Some(dst.span),
                ));
                return (Type::Unknown, None, None);
            }
            if value.ty != Type::Unknown
                && !types_compatible_with_value(element, &value.ty, value.const_value.as_ref())
            {
                diagnostics.push(Diagnostic::error(
                    format!(
                        "@memSet value expects `{}`, got `{}`",
                        element.display(),
                        value.ty.display()
                    ),
                    Some(value.span),
                ));
                return (Type::Unknown, None, None);
            }
            (Type::Unit, None, None)
        }
        ExprKind::Builtin(BuiltinKind::AllocatorCreate) => {
            let Some(allocator_value) =
                builtin_allocator_argument("allocator.create", callee.span, args, 2, diagnostics)
            else {
                return (Type::Unknown, None, None);
            };
            let type_arg = &args[1];
            let Some(Value::Type(element_ty)) = type_arg.const_value.as_ref() else {
                diagnostics.push(Diagnostic::error(
                    "allocator.create expects a type as its first argument",
                    Some(type_arg.span),
                ));
                return (Type::Unknown, None, None);
            };
            if !gc_allocatable_type(element_ty) {
                diagnostics.push(Diagnostic::error(
                    format!(
                        "allocator.create cannot allocate compile-time-only `{}`",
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
        ExprKind::Builtin(BuiltinKind::AllocatorAlloc) => {
            let Some(allocator_value) =
                builtin_allocator_argument("allocator.alloc", callee.span, args, 3, diagnostics)
            else {
                return (Type::Unknown, None, None);
            };
            let type_arg = &args[1];
            let Some(Value::Type(element_ty)) = type_arg.const_value.as_ref() else {
                diagnostics.push(Diagnostic::error(
                    "allocator.alloc expects a type as its first argument",
                    Some(type_arg.span),
                ));
                return (Type::Unknown, None, None);
            };
            if !gc_allocatable_type(element_ty) {
                diagnostics.push(Diagnostic::error(
                    format!(
                        "allocator.alloc cannot allocate compile-time-only `{}`",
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
                        "allocator.alloc length expects an integer value, got `{}`",
                        length.ty.display()
                    ),
                    Some(length.span),
                ));
                return (Type::Unknown, None, None);
            }
            if matches!(length.const_value, Some(Value::Int(value)) if value < 0) {
                diagnostics.push(Diagnostic::error(
                    "allocator.alloc length cannot be negative",
                    Some(length.span),
                ));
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
        ExprKind::Builtin(BuiltinKind::GcCollect) => {
            if args.len() != 1 {
                diagnostics.push(Diagnostic::error(
                    "gc.collect expects no arguments",
                    Some(callee.span),
                ));
                return (Type::Unknown, None, None);
            }
            if args[0].ty != Type::Gc {
                diagnostics.push(Diagnostic::error(
                    "gc.collect expects a `GC` receiver",
                    Some(args[0].span),
                ));
                return (Type::Unknown, None, None);
            }
            (Type::U64, None, None)
        }
        ExprKind::Builtin(BuiltinKind::AllocatorRealloc) => {
            let Some(allocator_value) =
                builtin_allocator_argument("allocator.realloc", callee.span, args, 3, diagnostics)
            else {
                return (Type::Unknown, None, None);
            };
            let allocator = allocator_kind_from_value(allocator_value);
            if matches!(allocator, Some(AllocatorKind::Arena | AllocatorKind::Stack)) {
                diagnostics.push(Diagnostic::error(
                    format!(
                        "allocator.realloc does not support `{}`",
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
                    "allocator.realloc expects a slice value",
                    Some(value.span),
                ));
                return (Type::Unknown, None, None);
            };
            if let (Some(value_allocator), Some(allocator)) = (value_allocator, allocator)
                && *value_allocator != allocator
            {
                diagnostics.push(Diagnostic::error(
                    format!(
                        "allocator.realloc with `{}` does not match value allocated with `{}`",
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
                        "allocator.realloc length expects an integer value, got `{}`",
                        length.ty.display()
                    ),
                    Some(length.span),
                ));
                return (Type::Unknown, None, None);
            }
            if matches!(length.const_value, Some(Value::Int(value)) if value < 0) {
                diagnostics.push(Diagnostic::error(
                    "allocator.realloc length cannot be negative",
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
        ExprKind::Builtin(BuiltinKind::AllocatorFree) => {
            let Some(allocator_value) =
                builtin_allocator_argument("allocator.free", callee.span, args, 2, diagnostics)
            else {
                return (Type::Unknown, None, None);
            };
            let allocator = allocator_kind_from_value(allocator_value);
            if matches!(allocator, Some(kind) if !matches!(kind, AllocatorKind::C)) {
                diagnostics.push(Diagnostic::error(
                    format!(
                        "allocator.free only supports `{}`",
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
                        "allocator.free with `{}` does not match value allocated with `{}`",
                        allocator.display(),
                        value_allocator.display()
                    ),
                    Some(value.span),
                ));
                return (Type::Unknown, None, None);
            }
            if !matches!(value.ty, Type::Pointer { .. } | Type::Slice { .. }) {
                diagnostics.push(Diagnostic::error(
                    "allocator.free expects a pointer or slice value",
                    Some(value.span),
                ));
                return (Type::Unknown, None, None);
            }
            (Type::Unit, None, None)
        }
        ExprKind::Builtin(BuiltinKind::Extern) => {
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
        ExprKind::Builtin(BuiltinKind::Target) => {
            if !args.is_empty() {
                diagnostics.push(Diagnostic::error(
                    "@target expects no arguments",
                    Some(callee.span),
                ));
                return (Type::Unknown, None, None);
            }
            (Type::Target, None, None)
        }
        ExprKind::Builtin(BuiltinKind::SystemLibrary) => {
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
        ExprKind::Builtin(BuiltinKind::JsModule) => {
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
        ExprKind::Builtin(BuiltinKind::LinkSet) => {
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
        ExprKind::Builtin(BuiltinKind::This) => {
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
                        name: item.name.clone().into(),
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
        ExprKind::Builtin(BuiltinKind::Import) => {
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

    Some(Diagnostic::error(
        format!("@{name} source and destination overlap; overlapping copies are not allowed"),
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
