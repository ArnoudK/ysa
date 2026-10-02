//! LLVM lowering for GC-owned native thread creation.

use inkwell::values::BasicValueEnum;
use ysa_mir::{FunctionId, Operand, Rvalue, SourceInfo};
use ysa_sema::Type;

use super::{BackendError, FunctionLowerer};

impl<'ctx> FunctionLowerer<'ctx, '_, '_, '_> {
    pub(super) fn lower_gc_thread_rvalue(
        &mut self,
        value: &Rvalue,
    ) -> Result<BasicValueEnum<'ctx>, BackendError> {
        match value {
            Rvalue::GcSpawn {
                source,
                gc,
                function,
                arg,
                out,
            } => self.lower_gc_spawn(source, gc, *function, arg, out),
            Rvalue::GcJoin { source, gc, handle } => self.lower_gc_join(source, gc, handle),
            _ => Err(BackendError::InvalidMir(
                "non-thread rvalue reached GC thread lowering".to_string(),
            )),
        }
    }

    fn lower_gc_join(
        &mut self,
        source: &SourceInfo,
        gc: &Operand,
        handle: &Operand,
    ) -> Result<BasicValueEnum<'ctx>, BackendError> {
        let gc = self.lower_operand_with_type(gc, None)?.into_struct_value();
        let runtime = self
            .builder
            .build_extract_value(gc, 0, "gc_join_runtime")
            .map_err(|error| BackendError::Llvm(error.to_string()))?
            .into_pointer_value();
        let handle = self
            .lower_operand_with_type(handle, Some(&Type::U64))?
            .into_int_value();
        let join = self
            .module
            .symbol_function_values
            .get("ysa_gc_join_thread")
            .copied()
            .ok_or_else(|| {
                BackendError::InvalidMir("missing declared callee `ysa_gc_join_thread`".to_string())
            })?;
        self.begin_native_call(source, false)?;
        let call = self
            .builder
            .build_call(join, &[runtime.into(), handle.into()], "gc_join")
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        self.end_native_call(false)?;
        call.try_as_basic_value().basic().ok_or_else(|| {
            BackendError::InvalidMir("GC thread join did not return a status".to_string())
        })
    }

    pub(super) fn lower_gc_spawn(
        &mut self,
        source: &SourceInfo,
        gc: &Operand,
        function: FunctionId,
        arg: &Operand,
        out: &Operand,
    ) -> Result<BasicValueEnum<'ctx>, BackendError> {
        let gc = self.lower_operand_with_type(gc, None)?.into_struct_value();
        let runtime = self
            .builder
            .build_extract_value(gc, 0, "gc_spawn_runtime")
            .map_err(|error| BackendError::Llvm(error.to_string()))?
            .into_pointer_value();
        let entry = self
            .module
            .mir_function_value(function)?
            .as_global_value()
            .as_pointer_value();
        let arg = self
            .lower_operand_with_type(arg, None)?
            .into_pointer_value();
        let out = self
            .lower_operand_with_type(out, None)?
            .into_pointer_value();
        let spawn = self
            .module
            .symbol_function_values
            .get("ysa_gc_spawn_thread")
            .copied()
            .ok_or_else(|| {
                BackendError::InvalidMir(
                    "missing declared callee `ysa_gc_spawn_thread`".to_string(),
                )
            })?;
        self.begin_native_call(source, false)?;
        let call = self
            .builder
            .build_call(
                spawn,
                &[runtime.into(), entry.into(), arg.into(), out.into()],
                "gc_spawn",
            )
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        self.end_native_call(false)?;
        call.try_as_basic_value().basic().ok_or_else(|| {
            BackendError::InvalidMir("GC thread spawn did not return a status".to_string())
        })
    }
}
