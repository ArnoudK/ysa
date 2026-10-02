//! Exact typed stack roots for the nonmoving collector.

use inkwell::{
    AddressSpace,
    builder::Builder,
    types::{AnyType, StructType},
    values::{BasicValueEnum, PointerValue},
};
use ysa_mir::{FunctionLiveness, Rvalue, Statement};

use super::{BackendError, FunctionLowerer, ModuleLowerer, type_contains_gc_trace_edges};

pub(super) struct GcRoots<'ctx> {
    frame: PointerValue<'ctx>,
    slots: Vec<Option<PointerValue<'ctx>>>,
    address_taken: Vec<bool>,
    liveness: FunctionLiveness,
}

fn gc_address_taken(function: &ysa_mir::MirFunction, local_count: usize) -> Vec<bool> {
    let mut address_taken = vec![false; local_count];
    for block in &function.blocks {
        for statement in &block.statements {
            let value = match statement {
                Statement::Assign { value, .. } | Statement::Eval { value, .. } => value,
                Statement::Asm { .. } => continue,
            };
            if let Rvalue::AddressOf { place, .. } = value
                && let Some(taken) = address_taken.get_mut(place.local.0 as usize)
            {
                *taken = true;
            }
        }
    }
    address_taken
}

fn store_root_fields<'ctx>(
    builder: &Builder<'ctx>,
    ty: StructType<'ctx>,
    storage: PointerValue<'ctx>,
    fields: [BasicValueEnum<'ctx>; 3],
    label: &str,
) -> Result<(), BackendError> {
    for (field, value) in [0u32, 1, 2].into_iter().zip(fields) {
        let field_ptr = builder
            .build_struct_gep(ty, storage, field, label)
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        builder
            .build_store(field_ptr, value)
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
    }
    Ok(())
}

fn initialize_traced_slot<'ctx>(
    module: &ModuleLowerer<'ctx, '_, '_>,
    builder: &Builder<'ctx>,
    slot_ty: StructType<'ctx>,
    slot: PointerValue<'ctx>,
    storage: PointerValue<'ctx>,
    local_ty: &ysa_sema::Type,
) -> Result<(), BackendError> {
    let llvm_ty = module.lower_basic_type(local_ty)?;
    let size = module
        .target_data
        .get_store_size(&llvm_ty.as_any_type_enum());
    let align = module
        .target_data
        .get_abi_alignment(&llvm_ty.as_any_type_enum());
    let usize_ty = module.pointer_sized_int_type()?;
    builder
        .build_memset(
            storage,
            align,
            module.context.i8_type().const_zero(),
            usize_ty.const_int(size, false),
        )
        .map_err(|error| BackendError::Llvm(error.to_string()))?;
    let trace = module.gc_trace_callback_ptr(local_ty)?;
    store_root_fields(
        builder,
        slot_ty,
        slot,
        [storage.into(), trace.into(), usize_ty.const_zero().into()],
        "gc_root_field",
    )
}

impl<'ctx> FunctionLowerer<'ctx, '_, '_, '_> {
    pub(super) fn create_gc_roots(
        module: &ModuleLowerer<'ctx, '_, '_>,
        function: &ysa_mir::MirFunction,
        builder: &Builder<'ctx>,
        locals: &[PointerValue<'ctx>],
    ) -> Result<Option<GcRoots<'ctx>>, BackendError> {
        if !module.module_uses_gc() {
            return Ok(None);
        }
        let traced = function
            .locals
            .iter()
            .enumerate()
            .filter(|(_, local)| type_contains_gc_trace_edges(&local.ty, module.mir))
            .collect::<Vec<_>>();
        if traced.is_empty() {
            return Ok(None);
        }
        let address_taken = gc_address_taken(function, locals.len());
        let ptr_ty = module.context.ptr_type(AddressSpace::default());
        let usize_ty = module.pointer_sized_int_type()?;
        let slot_ty = module
            .context
            .struct_type(&[ptr_ty.into(), ptr_ty.into(), usize_ty.into()], false);
        let frame_ty = module
            .context
            .struct_type(&[ptr_ty.into(), ptr_ty.into(), usize_ty.into()], false);
        let slot_count = u32::try_from(traced.len()).map_err(|_| {
            BackendError::InvalidMir("GC root slot count exceeds LLVM array limit".into())
        })?;
        let slot_array_ty = slot_ty.array_type(slot_count);
        let slots_storage = builder
            .build_alloca(slot_array_ty, "gc_root_slots")
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        let mut slot_by_local = vec![None; locals.len()];
        for (slot_index, (local_index, local)) in traced.into_iter().enumerate() {
            // SAFETY: `slot_index` is within the fixed array just allocated above.
            let slot = unsafe {
                builder.build_in_bounds_gep(
                    slot_array_ty,
                    slots_storage,
                    &[
                        usize_ty.const_zero(),
                        usize_ty.const_int(slot_index as u64, false),
                    ],
                    "gc_root_slot",
                )
            }
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
            let storage = locals.get(local_index).copied().ok_or_else(|| {
                BackendError::InvalidMir("GC root local has no stack storage".into())
            })?;
            initialize_traced_slot(module, builder, slot_ty, slot, storage, &local.ty)?;
            slot_by_local[local_index] = Some(slot);
        }
        let frame = builder
            .build_alloca(frame_ty, "gc_root_frame")
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        // SAFETY: at least one slot exists because `traced` was nonempty.
        let first_slot = unsafe {
            builder.build_in_bounds_gep(
                slot_array_ty,
                slots_storage,
                &[usize_ty.const_zero(), usize_ty.const_zero()],
                "gc_root_first_slot",
            )
        }
        .map_err(|error| BackendError::Llvm(error.to_string()))?;
        let frame_fields: [BasicValueEnum<'ctx>; 3] = [
            ptr_ty.const_null().into(),
            first_slot.into(),
            usize_ty.const_int(u64::from(slot_count), false).into(),
        ];
        store_root_fields(
            builder,
            frame_ty,
            frame,
            frame_fields,
            "gc_root_frame_field",
        )?;
        let push = module
            .module
            .get_function("ysa_gc_root_push")
            .ok_or_else(|| {
                BackendError::InvalidMir("GC root push runtime hook is missing".into())
            })?;
        builder
            .build_call(push, &[frame.into()], "")
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        Ok(Some(GcRoots {
            frame,
            slots: slot_by_local,
            address_taken,
            liveness: FunctionLiveness::analyze(function),
        }))
    }

    pub(super) fn set_gc_roots_for_statement(
        &self,
        block: usize,
        statement: usize,
    ) -> Result<(), BackendError> {
        let Some(roots) = &self.gc_roots else {
            return Ok(());
        };
        let live = roots
            .liveness
            .before_statement(block, statement)
            .ok_or_else(|| {
                BackendError::InvalidMir("GC root liveness is missing a statement".into())
            })?;
        self.set_gc_root_liveness(roots, live)
    }

    pub(super) fn set_gc_roots_for_terminator(&self, block: usize) -> Result<(), BackendError> {
        let Some(roots) = &self.gc_roots else {
            return Ok(());
        };
        let live = roots.liveness.before_terminator(block).ok_or_else(|| {
            BackendError::InvalidMir("GC root liveness is missing a terminator".into())
        })?;
        self.set_gc_root_liveness(roots, live)
    }

    fn set_gc_root_liveness(
        &self,
        roots: &GcRoots<'ctx>,
        live: &[bool],
    ) -> Result<(), BackendError> {
        let slot_ty = self.context().struct_type(
            &[
                self.context().ptr_type(AddressSpace::default()).into(),
                self.context().ptr_type(AddressSpace::default()).into(),
                self.module.pointer_sized_int_type()?.into(),
            ],
            false,
        );
        for (index, slot) in roots.slots.iter().enumerate() {
            let Some(slot) = slot else {
                continue;
            };
            let active = live.get(index).copied().unwrap_or(false) || roots.address_taken[index];
            let active_ptr = self
                .builder
                .build_struct_gep(slot_ty, *slot, 2, "gc_root_active_ptr")
                .map_err(|error| BackendError::Llvm(error.to_string()))?;
            self.builder
                .build_store(
                    active_ptr,
                    self.module
                        .pointer_sized_int_type()?
                        .const_int(u64::from(active), false),
                )
                .map_err(|error| BackendError::Llvm(error.to_string()))?;
        }
        Ok(())
    }

    pub(super) fn pop_gc_roots(&self) -> Result<(), BackendError> {
        let Some(roots) = &self.gc_roots else {
            return Ok(());
        };
        let pop = self
            .module
            .module
            .get_function("ysa_gc_root_pop")
            .ok_or_else(|| {
                BackendError::InvalidMir("GC root pop runtime hook is missing".into())
            })?;
        self.builder
            .build_call(pop, &[roots.frame.into()], "")
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        Ok(())
    }
}
