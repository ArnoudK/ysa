use std::borrow::Cow;
use std::ops::Range;
use std::path::Path;

use ysa_mir::MirAggregateKind;

use inkwell::llvm_sys::debuginfo::LLVMDIBuilderInsertDeclareRecordBefore;
use inkwell::{
    AddressSpace,
    debug_info::{
        AsDIScope, DIFlags, DIFlagsConstants, DIType, DWARFEmissionKind, DWARFSourceLanguage,
    },
    module::FlagBehavior,
    module::Module,
    types::{AnyType, StructType},
    values::{AsValueRef, InstructionValue, PointerValue},
};

use super::{
    Arc, BackendError, Context, DILexicalBlock, DISubprogram, HashMap, MirFunction, MirModule,
    ModuleDebugInfo, ModuleLowerer, RefCell, Statement, Terminator, Type,
};

const DW_ATE_ADDRESS: u32 = 1;
const DW_ATE_BOOLEAN: u32 = 2;
const DW_ATE_FLOAT: u32 = 4;
const DW_ATE_SIGNED: u32 = 5;
const DW_ATE_UNSIGNED: u32 = 7;

pub(super) fn create_debug_info<'ctx>(
    context: &'ctx Context,
    module: &Module<'ctx>,
    mir: &MirModule,
) -> Option<ModuleDebugInfo<'ctx>> {
    let source_path = mir.source_path.as_deref()?;
    let source_path = Path::new(source_path);
    let filename = source_path.file_name()?.to_str()?;
    let directory = source_path
        .parent()
        .and_then(|path| path.to_str())
        .unwrap_or(".");
    module.add_basic_value_flag(
        "Debug Info Version",
        FlagBehavior::Warning,
        context.i32_type().const_int(3, false),
    );
    let (builder, compile_unit) = module.create_debug_info_builder(
        true,
        DWARFSourceLanguage::C,
        filename,
        directory,
        "ysa",
        false,
        "",
        0,
        "",
        DWARFEmissionKind::Full,
        0,
        false,
        false,
        "",
        "",
    );
    let file = builder.create_file(filename, directory);
    Some(ModuleDebugInfo {
        builder,
        compile_unit,
        file,
    })
}

pub(super) fn function_debug_line(function: &MirFunction, mir: &MirModule) -> u32 {
    for block in &function.blocks {
        if let Some(statement) = block.statements.first() {
            let span = match statement {
                Statement::Assign { source, .. }
                | Statement::Eval { source, .. }
                | Statement::Asm { source, .. } => source.span,
            };
            return mir.line_col(span.start).0.max(1);
        }
        if let Terminator::Return {
            source: Some(source),
            ..
        }
        | Terminator::Switch { source, .. } = &block.terminator
        {
            return mir.line_col(source.span.start).0.max(1);
        }
    }
    1
}

pub(super) fn insert_debug_declare<'ctx>(
    debug: &ModuleDebugInfo<'ctx>,
    storage: PointerValue<'ctx>,
    variable: inkwell::debug_info::DILocalVariable<'ctx>,
    location: inkwell::debug_info::DILocation<'ctx>,
    instruction: InstructionValue<'ctx>,
) {
    let expression = debug.builder.create_expression(vec![]);
    // SAFETY: LLVM 21 returns debug records from declare insertion, but Inkwell's wrapper
    // still tries to reinterpret that result as an InstructionValue and panics. We call the
    // raw LLVM C API directly and intentionally ignore the returned debug record because we
    // only need the side effect of attaching the declaration to the instruction stream.
    unsafe {
        LLVMDIBuilderInsertDeclareRecordBefore(
            debug.builder.as_mut_ptr(),
            storage.as_value_ref(),
            variable.as_mut_ptr(),
            expression.as_mut_ptr(),
            location.as_mut_ptr(),
            instruction.as_value_ref(),
        );
    }
}

pub(super) fn debug_type_for<'ctx>(
    module: &ModuleLowerer<'ctx, '_, '_>,
    ty: &Type,
) -> Result<DIType<'ctx>, BackendError> {
    match ty {
        Type::Bool => debug_basic_type(module, "bool", 8, DW_ATE_BOOLEAN),
        Type::I8 => debug_basic_type(module, "i8", 8, DW_ATE_SIGNED),
        Type::U8 => debug_basic_type(module, "u8", 8, DW_ATE_UNSIGNED),
        Type::I16 => debug_basic_type(module, "i16", 16, DW_ATE_SIGNED),
        Type::U16 => debug_basic_type(module, "u16", 16, DW_ATE_UNSIGNED),
        Type::I32 => debug_basic_type(module, "i32", 32, DW_ATE_SIGNED),
        Type::U32 => debug_basic_type(module, "u32", 32, DW_ATE_UNSIGNED),
        Type::I64 => debug_basic_type(module, "i64", 64, DW_ATE_SIGNED),
        Type::U64 | Type::ConstInt => debug_basic_type(module, "u64", 64, DW_ATE_UNSIGNED),
        Type::USize => debug_basic_type(module, "usize", 64, DW_ATE_UNSIGNED),
        Type::ISize => debug_basic_type(module, "isize", 64, DW_ATE_SIGNED),
        Type::Flags { aggregate, repr } => debug_basic_type(
            module,
            aggregate.name.as_ref(),
            u64::from(repr.bit_width()),
            DW_ATE_UNSIGNED,
        ),
        Type::ConstFloat => Err(BackendError::InvalidMir(
            "untyped float reached LLVM debug type lowering".to_string(),
        )),
        Type::F32 => debug_basic_type(module, "f32", 32, DW_ATE_FLOAT),
        Type::F64 => debug_basic_type(module, "f64", 64, DW_ATE_FLOAT),
        Type::Pointer { pointee, .. }
        | Type::UnknownArray {
            element: pointee, ..
        } => debug_pointer_type(module, ty, pointee),
        Type::Atomic(inner) => debug_type_for(module, inner),
        Type::FixedArray { element, len } => debug_fixed_array_type(module, element, *len),
        Type::Aggregate(aggregate) => debug_aggregate_type(module, aggregate),
        Type::Option(_)
        | Type::ErrorUnion { .. }
        | Type::String
        | Type::Slice { .. }
        | Type::Allocator
        | Type::Gc
        | Type::Proc { .. }
        | Type::DynamicProtocol(_) => debug_builtin_composite_type(module, ty),
        Type::Unit => debug_basic_type(module, "void", 0, DW_ATE_ADDRESS),
        Type::Type
        | Type::Abi
        | Type::Link
        | Type::LinkSet
        | Type::MemoryOrder
        | Type::Module(_)
        | Type::Unknown => Err(BackendError::Unsupported(format!(
            "debug info for type `{ty:?}` is not supported"
        ))),
    }
}

fn debug_pointer_type<'ctx>(
    module: &ModuleLowerer<'ctx, '_, '_>,
    ty: &Type,
    pointee: &Type,
) -> Result<DIType<'ctx>, BackendError> {
    let debug = module.debug.as_ref().ok_or_else(|| {
        BackendError::Unsupported("debug type requested without debug info enabled".to_string())
    })?;
    let pointee_ty = debug_type_for(module, pointee)?;
    let pointer_bits = debug_pointer_bits(module)?;
    Ok(debug
        .builder
        .create_pointer_type(
            &debug_type_name(ty),
            pointee_ty,
            pointer_bits,
            0,
            AddressSpace::default(),
        )
        .as_type())
}

fn debug_pointer_bits(module: &ModuleLowerer<'_, '_, '_>) -> Result<u64, BackendError> {
    module
        .target
        .pointer_size()
        .and_then(|bytes| bytes.checked_mul(8))
        .ok_or_else(|| {
            BackendError::Unsupported(format!(
                "target `{}` does not have a supported debug pointer representation",
                module.target.name()
            ))
        })
}

fn debug_fixed_array_type<'ctx>(
    module: &ModuleLowerer<'ctx, '_, '_>,
    element: &Type,
    len: u64,
) -> Result<DIType<'ctx>, BackendError> {
    let debug = module.debug.as_ref().ok_or_else(|| {
        BackendError::Unsupported("debug type requested without debug info enabled".to_string())
    })?;
    let element_ty = debug_type_for(module, element)?;
    let element_basic_ty = module.lower_basic_type(element)?;
    let element_size = module
        .target_data
        .get_store_size(&element_basic_ty.as_any_type_enum());
    let element_align = module
        .target_data
        .get_abi_alignment(&element_basic_ty.as_any_type_enum());
    let upper = i64::try_from(len).map_err(|_| {
        BackendError::InvalidMir("fixed array debug length is too large".to_string())
    })?;
    Ok(debug
        .builder
        .create_array_type(
            element_ty,
            element_size.saturating_mul(len).saturating_mul(8),
            element_align.saturating_mul(8),
            &[Range {
                start: 0,
                end: upper,
            }],
        )
        .as_type())
}

fn debug_builtin_composite_type<'ctx>(
    module: &ModuleLowerer<'ctx, '_, '_>,
    ty: &Type,
) -> Result<DIType<'ctx>, BackendError> {
    let (name, field_names, field_types) = match ty {
        Type::Option(inner) => (
            debug_type_name(ty),
            vec![String::from("$tag"), String::from("$some")],
            vec![Type::Bool, inner.as_ref().clone()],
        ),
        Type::ErrorUnion { error, payload } => (
            debug_type_name(ty),
            vec![
                String::from("$tag"),
                String::from("$err"),
                String::from("$ok"),
            ],
            vec![Type::Bool, error.as_ref().clone(), payload.as_ref().clone()],
        ),
        Type::String => (
            debug_type_name(ty),
            vec![String::from("len"), String::from("bytes")],
            vec![
                Type::U64,
                Type::Pointer {
                    pointee: Arc::new(Type::U8),
                    mutable: false,
                    gc_managed: false,
                    allocator: None,
                },
            ],
        ),
        Type::Slice {
            element,
            gc_managed,
            allocator,
            mutable,
            ..
        } => (
            debug_type_name(ty),
            vec![String::from("len"), String::from("ptr")],
            vec![
                Type::U64,
                Type::Pointer {
                    pointee: Arc::clone(element),
                    mutable: *mutable,
                    gc_managed: *gc_managed,
                    allocator: *allocator,
                },
            ],
        ),
        Type::Allocator | Type::Gc => (
            if matches!(ty, Type::Allocator) {
                "Allocator"
            } else {
                "GC"
            }
            .to_string(),
            vec![String::from("kind"), String::from("state")],
            vec![
                Type::U8,
                Type::Pointer {
                    pointee: Arc::new(Type::U8),
                    mutable: true,
                    gc_managed: false,
                    allocator: None,
                },
            ],
        ),
        Type::Proc { .. } => {
            let raw_pointer = Type::Pointer {
                pointee: Arc::new(Type::U8),
                mutable: false,
                gc_managed: false,
                allocator: None,
            };
            (
                debug_type_name(ty),
                vec![String::from("code"), String::from("environment")],
                vec![raw_pointer.clone(), raw_pointer],
            )
        }
        Type::DynamicProtocol(_) => {
            let raw_pointer = Type::Pointer {
                pointee: Arc::new(Type::U8),
                mutable: false,
                gc_managed: false,
                allocator: None,
            };
            (
                debug_type_name(ty),
                vec![String::from("object"), String::from("methods")],
                vec![raw_pointer.clone(), raw_pointer],
            )
        }
        _ => {
            return Err(BackendError::InvalidMir(format!(
                "type `{ty:?}` is not a built-in debug composite"
            )));
        }
    };
    debug_lowered_composite_type(module, &name, ty, &field_names, &field_types)
}

pub(super) fn debug_basic_type<'ctx>(
    module: &ModuleLowerer<'ctx, '_, '_>,
    name: &str,
    bits: u64,
    encoding: u32,
) -> Result<DIType<'ctx>, BackendError> {
    let debug = module.debug.as_ref().ok_or_else(|| {
        BackendError::Unsupported("debug type requested without debug info enabled".to_string())
    })?;
    Ok(debug
        .builder
        .create_basic_type(name, bits, encoding, DIFlags::PUBLIC)
        .map_err(|error| BackendError::Llvm(error.to_string()))?
        .as_type())
}

pub(super) fn debug_lowered_composite_type<'ctx>(
    module: &ModuleLowerer<'ctx, '_, '_>,
    type_name: &str,
    lowered_ty: &Type,
    field_names: &[String],
    field_types: &[Type],
) -> Result<DIType<'ctx>, BackendError> {
    module.debug.as_ref().ok_or_else(|| {
        BackendError::Unsupported("composite debug type requested without debug info".to_string())
    })?;
    let llvm_struct = module.lower_basic_type(lowered_ty)?.into_struct_type();
    build_debug_composite_type(module, type_name, field_names, field_types, llvm_struct)
}

pub(super) fn build_debug_composite_type<'ctx>(
    module: &ModuleLowerer<'ctx, '_, '_>,
    name: &str,
    field_names: &[String],
    field_types: &[Type],
    llvm_struct: StructType<'ctx>,
) -> Result<DIType<'ctx>, BackendError> {
    let debug = module.debug.as_ref().ok_or_else(|| {
        BackendError::Unsupported("composite debug type requested without debug info".to_string())
    })?;
    let mut members = Vec::with_capacity(field_names.len());
    for (index, (field_name, field_ty)) in field_names.iter().zip(field_types.iter()).enumerate() {
        let member_name = debug_member_name(field_name);
        let member_ty = debug_type_for(module, field_ty)?;
        let llvm_field_ty = llvm_struct
            .get_field_type_at_index(crate::llvm_index(index, "debug field index")?)
            .ok_or_else(|| {
                BackendError::InvalidMir(format!("missing LLVM field {index} for `{name}`"))
            })?;
        let size_bits = module.target_data.get_bit_size(&llvm_field_ty);
        let align_bits = module.target_data.get_abi_alignment(&llvm_field_ty) * 8;
        let offset_bits = module
            .target_data
            .offset_of_element(
                &llvm_struct,
                crate::llvm_index(index, "debug field offset index")?,
            )
            .unwrap_or(0)
            * 8;
        members.push(
            debug
                .builder
                .create_member_type(
                    debug.compile_unit.as_debug_info_scope(),
                    member_name.as_ref(),
                    debug.file,
                    1,
                    size_bits,
                    align_bits,
                    offset_bits,
                    DIFlags::PUBLIC,
                    member_ty,
                )
                .as_type(),
        );
    }
    Ok(debug
        .builder
        .create_struct_type(
            debug.compile_unit.as_debug_info_scope(),
            name,
            debug.file,
            1,
            module.target_data.get_bit_size(&llvm_struct),
            module.target_data.get_abi_alignment(&llvm_struct) * 8,
            DIFlags::PUBLIC,
            None,
            &members,
            0,
            None,
            name,
        )
        .as_type())
}

pub(super) fn debug_member_name(field_name: &str) -> Cow<'_, str> {
    match field_name {
        "$tag" => Cow::Borrowed("tag"),
        "$some" => Cow::Borrowed("some"),
        "$err" => Cow::Borrowed("err"),
        "$ok" => Cow::Borrowed("ok"),
        other => Cow::Borrowed(other),
    }
}

pub(super) fn debug_aggregate_type<'ctx>(
    module: &ModuleLowerer<'ctx, '_, '_>,
    aggregate: &ysa_sema::AggregateType,
) -> Result<DIType<'ctx>, BackendError> {
    let shape_key = module
        .mir
        .structs
        .key_for_aggregate(aggregate)
        .ok_or_else(|| {
            BackendError::InvalidMir(format!(
                "aggregate `{}` has unresolved semantic identity",
                aggregate.name
            ))
        })?;
    if let Some(cached) = module
        .debug_aggregate_types
        .borrow()
        .get(shape_key)
        .copied()
    {
        return Ok(cached.as_type());
    }
    let debug = module.debug.as_ref().ok_or_else(|| {
        BackendError::Unsupported("aggregate debug type requested without debug info".to_string())
    })?;
    // SAFETY: LLVM requires a temporary derived type to break recursive aggregate debug-type
    // construction. The placeholder is replaced below before debug info is finalized.
    let placeholder = unsafe {
        debug
            .builder
            .create_placeholder_derived_type(module.context)
    };
    module
        .debug_aggregate_types
        .borrow_mut()
        .insert(shape_key.clone(), placeholder);

    let shape = module.mir.structs.get_key(shape_key).ok_or_else(|| {
        BackendError::InvalidMir(format!("missing MIR shape for `{}`", aggregate.name))
    })?;
    let llvm_struct = module.struct_types.get(shape_key).copied().ok_or_else(|| {
        BackendError::InvalidMir(format!("missing LLVM struct type for `{}`", aggregate.name))
    })?;

    let (field_names, field_types) = if shape.kind == MirAggregateKind::Union {
        // Union debug info describes the overlapping integer storage slot;
        // member identities are not statically meaningful without a tag.
        let mut width = 8u32;
        for member_ty in &shape.field_types {
            width = width.max(module.member_storage_width(member_ty)?);
        }
        let storage_ty = match width {
            8 => Type::U8,
            16 => Type::U16,
            32 => Type::U32,
            _ => Type::U64,
        };
        (vec!["$storage".to_string()], vec![storage_ty])
    } else {
        (shape.field_names.clone(), shape.field_types.clone())
    };

    let composite = build_debug_composite_type(
        module,
        &aggregate.name,
        &field_names,
        &field_types,
        llvm_struct,
    )?;
    let typedef = debug.builder.create_typedef(
        composite,
        &aggregate.name,
        debug.file,
        1,
        debug.compile_unit.as_debug_info_scope(),
        0,
    );
    // SAFETY: `placeholder` was created by this builder for this context and has not previously
    // been replaced; `typedef` is the completed type that occupies the same recursive slot.
    unsafe {
        debug
            .builder
            .replace_placeholder_derived_type(placeholder, typedef);
    }
    module
        .debug_aggregate_types
        .borrow_mut()
        .insert(shape_key.clone(), typedef);
    Ok(typedef.as_type())
}

pub(super) fn debug_type_name(ty: &Type) -> String {
    match ty {
        Type::Bool => "bool".to_string(),
        Type::I8 => "i8".to_string(),
        Type::U8 => "u8".to_string(),
        Type::I16 => "i16".to_string(),
        Type::U16 => "u16".to_string(),
        Type::I32 => "i32".to_string(),
        Type::U32 => "u32".to_string(),
        Type::I64 => "i64".to_string(),
        Type::U64 => "u64".to_string(),
        Type::USize => "usize".to_string(),
        Type::ISize => "isize".to_string(),
        Type::F32 => "f32".to_string(),
        Type::F64 => "f64".to_string(),
        Type::ConstInt => "const_int".to_string(),
        Type::ConstFloat => "const_float".to_string(),
        Type::Unit => "void".to_string(),
        Type::String => "string".to_string(),
        Type::Slice { element, .. } => format!("[]{}", debug_type_name(element)),
        Type::UnknownArray {
            element,
            zero_terminated,
            ..
        } => {
            let prefix = if *zero_terminated { "[*:0]" } else { "[*]" };
            format!("{prefix}{}", debug_type_name(element))
        }
        Type::FixedArray { element, len } => format!("[{len}]{}", debug_type_name(element)),
        Type::Option(inner) => format!("?{}", debug_type_name(inner)),
        Type::Pointer {
            pointee, mutable, ..
        } => {
            if *mutable {
                format!("^mut {}", debug_type_name(pointee))
            } else {
                format!("^{}", debug_type_name(pointee))
            }
        }
        Type::Aggregate(aggregate) | Type::Flags { aggregate, .. } => aggregate.name.to_string(),
        Type::ErrorUnion { error, payload } => {
            format!("{}!{}", debug_type_name(error), debug_type_name(payload))
        }
        Type::Atomic(inner) => format!("@atomic({})", debug_type_name(inner)),
        Type::Type => "type".to_string(),
        Type::Allocator => "Allocator".to_string(),
        Type::Gc => "GC".to_string(),
        Type::Abi => "Abi".to_string(),
        Type::Link => "Link".to_string(),
        Type::LinkSet => "LinkSet".to_string(),
        Type::MemoryOrder => "MemoryOrder".to_string(),
        Type::Proc { .. } => "proc".to_string(),
        Type::DynamicProtocol(protocol) => format!("@protocol({})", protocol.name),
        Type::Module(name) => format!("module({name:?})"),
        Type::Unknown => "unknown".to_string(),
    }
}

pub(super) fn debug_subroutine_type<'ctx>(
    module: &ModuleLowerer<'ctx, '_, '_>,
    function: &MirFunction,
) -> Result<inkwell::debug_info::DISubroutineType<'ctx>, BackendError> {
    let debug = module.debug.as_ref().ok_or_else(|| {
        BackendError::Unsupported("subroutine debug type requested without debug info".to_string())
    })?;
    let return_type = match function.return_type {
        Type::Unit => None,
        _ => Some(debug_type_for(module, &function.return_type)?),
    };
    let mut parameter_types = Vec::with_capacity(function.param_count);
    for local in function.locals.iter().take(function.param_count) {
        parameter_types.push(debug_type_for(module, &local.ty)?);
    }
    Ok(debug.builder.create_subroutine_type(
        debug.file,
        return_type,
        &parameter_types,
        DIFlags::PUBLIC,
    ))
}

pub(super) fn lexical_scope_for_span<'ctx>(
    module: &ModuleLowerer<'ctx, '_, '_>,
    debug_scope: DISubprogram<'ctx>,
    lexical_blocks: &RefCell<HashMap<(u32, u32), DILexicalBlock<'ctx>>>,
    span: ysa_diagnostics::Span,
) -> Option<inkwell::debug_info::DIScope<'ctx>> {
    let debug = module.debug.as_ref()?;
    let (line, column) = module.mir.line_col(span.start);
    let key = (line.max(1), column.max(1));
    if let Some(scope) = lexical_blocks.borrow().get(&key).copied() {
        return Some(scope.as_debug_info_scope());
    }
    let scope = debug.builder.create_lexical_block(
        debug_scope.as_debug_info_scope(),
        debug.file,
        key.0,
        key.1,
    );
    lexical_blocks.borrow_mut().insert(key, scope);
    Some(scope.as_debug_info_scope())
}
