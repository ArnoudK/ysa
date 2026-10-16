use std::{cell::RefCell, collections::HashMap};

use inkwell::{
    basic_block::BasicBlock,
    debug_info::{AsDIScope, DIFlags, DIFlagsConstants, DILexicalBlock, DISubprogram},
    types::{AnyType, BasicTypeEnum, StructType},
    values::{
        BasicValue, BasicValueEnum, FunctionValue, InstructionValue, IntValue, PointerValue,
        StructValue,
    },
};
use ysa_mir::{
    BasicBlockId, CallAbi, Constant, MirFunction, Operand, Rvalue, Statement, Terminator,
};
use ysa_sema::Type;

use super::{
    BackendError, BackendSource, FunctionLowerer, ModuleLowerer, debug_subroutine_type,
    debug_type_for, function_debug_line, function_source_path, insert_debug_declare,
    lexical_scope_for_span, mir_struct_shape,
};

fn create_function_debug_scope<'ctx>(
    module: &ModuleLowerer<'ctx, '_, '_>,
    function: &MirFunction,
    llvm_function: FunctionValue<'ctx>,
) -> Result<Option<DISubprogram<'ctx>>, BackendError> {
    let Some(debug) = module.debug.as_ref() else {
        return Ok(None);
    };
    let line = function_debug_line(function, module.mir);
    let subroutine_type = debug_subroutine_type(module, function)?;
    let symbol_name = module.function_symbol_name(function);
    let subprogram = debug.builder.create_function(
        debug.compile_unit.as_debug_info_scope(),
        &function.name,
        Some(&symbol_name),
        debug.file,
        line,
        subroutine_type,
        true,
        true,
        line,
        DIFlags::PUBLIC,
        false,
    );
    llvm_function.set_subprogram(subprogram);
    Ok(Some(subprogram))
}

fn declare_debug_locals<'ctx>(
    module: &ModuleLowerer<'ctx, '_, '_>,
    function: &MirFunction,
    debug_scope: Option<DISubprogram<'ctx>>,
    lexical_blocks: &RefCell<HashMap<(u32, u32), DILexicalBlock<'ctx>>>,
    locals: &[PointerValue<'ctx>],
    declare_anchor: Option<InstructionValue<'ctx>>,
) -> Result<(), BackendError> {
    let (Some(debug), Some(debug_scope)) = (module.debug.as_ref(), debug_scope) else {
        return Ok(());
    };
    let line = function_debug_line(function, module.mir);
    let location = debug.builder.create_debug_location(
        module.context,
        line,
        1,
        debug_scope.as_debug_info_scope(),
        None,
    );
    for (index, local) in function.locals.iter().enumerate() {
        let storage = locals.get(index).copied().ok_or_else(|| {
            BackendError::InvalidMir(format!(
                "local {} missing stack storage in `{}`",
                index,
                module.function_symbol_name(function)
            ))
        })?;
        let ty = debug_type_for(module, &local.ty)?;
        let variable = if index < function.param_count {
            debug.builder.create_parameter_variable(
                debug_scope.as_debug_info_scope(),
                &local.name,
                crate::llvm_index(index + 1, "function parameter index")?,
                debug.file,
                line,
                ty,
                true,
                DIFlags::PUBLIC,
            )
        } else {
            let scope = local
                .definition_span
                .and_then(|span| lexical_scope_for_span(module, debug_scope, lexical_blocks, span))
                .unwrap_or_else(|| debug_scope.as_debug_info_scope());
            debug.builder.create_auto_variable(
                scope,
                &local.name,
                debug.file,
                line,
                ty,
                true,
                DIFlags::PUBLIC,
                0,
            )
        };
        if let Some(anchor) = declare_anchor {
            insert_debug_declare(debug, storage, variable, location, anchor);
        }
    }
    Ok(())
}

impl<'ctx, 'a, 'mir, 'm> FunctionLowerer<'ctx, 'a, 'mir, 'm> {
    pub(super) fn new(
        module: &'a ModuleLowerer<'ctx, 'mir, 'm>,
        function: &'mir MirFunction,
        llvm_function: FunctionValue<'ctx>,
    ) -> Result<Self, BackendError> {
        let debug_scope = create_function_debug_scope(module, function, llvm_function)?;
        let blocks = function
            .blocks
            .iter()
            .map(|block| {
                module
                    .context
                    .append_basic_block(llvm_function, &format!("bb{}", block.id.0))
            })
            .collect::<Vec<_>>();
        let entry_builder = module.context.create_builder();
        entry_builder.position_at_end(blocks[0]);
        let lexical_blocks = RefCell::new(HashMap::new());
        let mut declare_anchor = None;
        if let (Some(debug), Some(debug_scope)) = (module.debug.as_ref(), debug_scope) {
            let line = function_debug_line(function, module.mir);
            let location = debug.builder.create_debug_location(
                module.context,
                line,
                1,
                debug_scope.as_debug_info_scope(),
                None,
            );
            entry_builder.set_current_debug_location(location);
        }
        let mut locals = Vec::with_capacity(function.locals.len());
        for local in &function.locals {
            let alloca = entry_builder
                .build_alloca(module.lower_basic_type(&local.ty)?, &local.name)
                .map_err(|error| BackendError::Llvm(error.to_string()))?;
            if declare_anchor.is_none() {
                declare_anchor = alloca.as_instruction_value();
            }
            locals.push(alloca);
        }
        let gc_roots = Self::create_gc_roots(module, function, &entry_builder, &locals)?;
        for (index, param) in llvm_function
            .get_param_iter()
            .take(function.param_count)
            .enumerate()
        {
            let ptr = locals.get(index).copied().ok_or_else(|| {
                BackendError::InvalidMir(format!(
                    "parameter {} missing local storage in `{}`",
                    index,
                    module.function_symbol_name(function)
                ))
            })?;
            let store = entry_builder
                .build_store(ptr, param)
                .map_err(|error| BackendError::Llvm(error.to_string()))?;
            if declare_anchor.is_none() {
                declare_anchor = Some(store);
            }
        }
        let gc_context = if module.function_uses_gc_hidden_param(function) {
            llvm_function
                .get_nth_param(crate::llvm_index(
                    function.param_count,
                    "sret parameter index",
                )?)
                .map(|param| param.into_pointer_value())
        } else {
            None
        };
        declare_debug_locals(
            module,
            function,
            debug_scope,
            &lexical_blocks,
            &locals,
            declare_anchor,
        )?;
        Ok(Self {
            module,
            builder: &module.builder,
            function,
            current_source_span: None,
            llvm_function,
            debug_scope,
            lexical_blocks,
            blocks,
            gc_context,
            locals,
            gc_roots,
        })
    }

    pub(super) fn lower(&mut self) -> Result<(), BackendError> {
        for block in &self.function.blocks {
            self.current_source_span = None;
            let llvm_block = self.block(block.id)?;
            self.builder.position_at_end(llvm_block);
            // The module builder is reused across every function. A block without a
            // source-bearing statement (for example, an ordered-match goto node) must
            // not inherit the previous block's or previous function's debug scope.
            self.builder.unset_current_debug_location();
            for (statement_index, statement) in block.statements.iter().enumerate() {
                self.set_gc_roots_for_statement(block.id.0 as usize, statement_index)?;
                self.lower_statement(statement)?;
            }
            if self
                .builder
                .get_insert_block()
                .and_then(inkwell::basic_block::BasicBlock::get_terminator)
                .is_none()
            {
                self.set_gc_roots_for_terminator(block.id.0 as usize)?;
                self.lower_terminator(&block.terminator)?;
            }
        }
        Ok(())
    }

    /// Reserves one temporary slot per source site, even inside a loop.
    pub(super) fn entry_alloca(
        &self,
        ty: BasicTypeEnum<'ctx>,
        name: &str,
    ) -> Result<PointerValue<'ctx>, BackendError> {
        let entry = self.llvm_function.get_first_basic_block().ok_or_else(|| {
            BackendError::InvalidMir("temporary storage requires a function entry block".into())
        })?;
        let builder = self.context().create_builder();
        if let Some(first) = entry.get_first_instruction() {
            builder.position_before(&first);
        } else {
            builder.position_at_end(entry);
        }
        builder
            .build_alloca(ty, name)
            .map_err(|error| BackendError::Llvm(error.to_string()))
    }

    fn lower_statement(&mut self, statement: &Statement) -> Result<(), BackendError> {
        let source = match statement {
            Statement::Assign { source, .. }
            | Statement::Eval { source, .. }
            | Statement::Asm { source, .. } => {
                self.set_debug_location(source.span);
                Some(source.span)
            }
        };
        self.current_source_span = source;
        self.lower_statement_inner(statement)
            .map_err(|error| match source {
                Some(span) => BackendError::Located {
                    error: Box::new(error),
                    source: Box::new(BackendSource {
                        source_path: function_source_path(self.function).map(str::to_owned),
                        span,
                    }),
                },
                None => error,
            })
    }

    fn lower_statement_inner(&mut self, statement: &Statement) -> Result<(), BackendError> {
        match statement {
            Statement::Assign { target, value, .. } => {
                let ptr = self.lower_place_ptr(target)?;
                let target_ty = self.place_type(target)?;
                if let Rvalue::ArraySplat { ty, value, .. } = value {
                    return self.lower_array_splat_into(ptr, ty, value);
                }
                let value = self.lower_rvalue(value, Some(&target_ty))?;
                self.store_value(ptr, &target_ty, value)
            }
            Statement::Asm {
                source,
                template,
                operands,
                clobbers,
                noreturn,
                ..
            } => {
                self.begin_native_call(source, false)?;
                self.lower_asm_statement(template, operands, clobbers, *noreturn)?;
                if !noreturn {
                    self.end_native_call(false)?;
                }
                Ok(())
            }
            Statement::Eval { value, .. } => match value {
                Rvalue::ArraySplat { ty, value, .. } => {
                    let storage =
                        self.entry_alloca(self.module.lower_basic_type(ty)?, "splat_storage")?;
                    self.lower_array_splat_into(storage, ty, value)
                }
                Rvalue::GcEnable { .. } => Ok(()),
                Rvalue::Call {
                    ty: Type::Unit,
                    params,
                    callee,
                    abi,
                    args,
                    safepoint,
                    source,
                    ..
                } => {
                    let callee_symbol = self.module.call_target_display(callee)?;
                    let function = self.module.call_target_function(callee)?;
                    let args = self.lower_call_arguments(
                        callee,
                        function,
                        *abi,
                        (args, params),
                        &callee_symbol,
                    )?;
                    if matches!(abi, CallAbi::NativeC | CallAbi::NativeCUnsafe) {
                        self.begin_native_call(source, matches!(abi, CallAbi::NativeCUnsafe))?;
                    }
                    let call = self
                        .builder
                        .build_call(function, &args, "call")
                        .map_err(|error| BackendError::Llvm(error.to_string()))?;
                    if *safepoint {
                        self.module.annotate_safepoint_callsite(
                            call,
                            self.function,
                            source,
                            &callee_symbol,
                        );
                    }
                    if matches!(abi, CallAbi::NativeC | CallAbi::NativeCUnsafe) {
                        self.end_native_call(matches!(abi, CallAbi::NativeCUnsafe))?;
                    }
                    Ok(())
                }
                _ => {
                    let _ = self.lower_rvalue(value, None)?;
                    Ok(())
                }
            },
        }
    }

    fn lower_terminator(&mut self, terminator: &Terminator) -> Result<(), BackendError> {
        self.current_source_span = match terminator {
            Terminator::Return {
                source: Some(source),
                ..
            }
            | Terminator::Switch { source, .. }
            | Terminator::Unreachable { source } => {
                self.set_debug_location(source.span);
                Some(source.span)
            }
            Terminator::Return { source: None, .. } | Terminator::Goto { .. } => None,
        };
        match terminator {
            Terminator::Unreachable { .. } => {
                self.builder
                    .build_unreachable()
                    .map_err(|error| BackendError::Llvm(error.to_string()))?;
                Ok(())
            }
            Terminator::Return {
                value: Some(value), ..
            } => {
                let value =
                    self.lower_operand_with_type(value, Some(&self.function.return_type))?;
                self.pop_gc_roots()?;
                self.builder
                    .build_return(Some(&value))
                    .map_err(|error| BackendError::Llvm(error.to_string()))?;
                Ok(())
            }
            Terminator::Return { value: None, .. } => {
                self.pop_gc_roots()?;
                self.builder
                    .build_return(None)
                    .map_err(|error| BackendError::Llvm(error.to_string()))?;
                Ok(())
            }
            Terminator::Goto { target } => {
                self.builder
                    .build_unconditional_branch(self.block(*target)?)
                    .map_err(|error| BackendError::Llvm(error.to_string()))?;
                Ok(())
            }
            Terminator::Switch {
                discr,
                arms,
                otherwise,
                ..
            } => {
                let default_block = self.block(otherwise.ok_or_else(|| {
                    BackendError::Unsupported(
                        "LLVM lowering requires an explicit otherwise block for `match`"
                            .to_string(),
                    )
                })?)?;
                if arms
                    .iter()
                    .any(|(constant, _)| matches!(constant, Constant::String(_)))
                {
                    let discr = self.lower_operand_with_type(discr, Some(&Type::String))?;
                    self.lower_string_match(discr, arms, default_block)
                } else {
                    let discr = self.lower_operand(discr)?.into_int_value();
                    let branches = arms
                        .iter()
                        .map(|(constant, target)| {
                            let constant =
                                self.lower_switch_constant(discr.get_type(), constant)?;
                            Ok((constant, self.block(*target)?))
                        })
                        .collect::<Result<Vec<_>, BackendError>>()?;
                    self.builder
                        .build_switch(discr, default_block, &branches)
                        .map_err(|error| BackendError::Llvm(error.to_string()))?;
                    Ok(())
                }
            }
        }
    }

    fn set_debug_location(&self, span: ysa_diagnostics::Span) {
        let Some(debug_scope) = self
            .debug_scope
            .and_then(|scope| {
                lexical_scope_for_span(self.module, scope, &self.lexical_blocks, span)
            })
            .or_else(|| {
                self.debug_scope
                    .map(inkwell::debug_info::AsDIScope::as_debug_info_scope)
            })
        else {
            return;
        };
        let Some(debug) = self.module.debug.as_ref() else {
            return;
        };
        let (line, column) = self.module.mir.line_col(span.start);
        let location = debug.builder.create_debug_location(
            self.module.context,
            line.max(1),
            column.max(1),
            debug_scope,
            None,
        );
        self.builder.set_current_debug_location(location);
    }

    #[expect(
        clippy::unused_self,
        reason = "switch constant lowering is part of the stateful function-lowering interface"
    )]
    fn lower_switch_constant(
        &self,
        discr_ty: inkwell::types::IntType<'ctx>,
        constant: &Constant,
    ) -> Result<IntValue<'ctx>, BackendError> {
        match constant {
            Constant::Int(value) => Ok(discr_ty.const_int(value.cast_unsigned(), true)),
            Constant::F32(_) | Constant::F64(_) => Err(BackendError::Unsupported(
                "float `match` lowering to LLVM is not implemented yet".to_string(),
            )),
            Constant::Bool(value) => Ok(discr_ty.const_int(u64::from(*value), false)),
            Constant::String(_) | Constant::Null(_) | Constant::ProcRef { .. } => {
                Err(BackendError::Unsupported(
                    "string `match` lowering to LLVM is not implemented yet".to_string(),
                ))
            }
        }
    }

    fn lower_string_match(
        &mut self,
        discr: BasicValueEnum<'ctx>,
        arms: &[(Constant, BasicBlockId)],
        default_block: BasicBlock<'ctx>,
    ) -> Result<(), BackendError> {
        let entry = self.builder.get_insert_block().ok_or_else(|| {
            BackendError::InvalidMir("string match lowering lost insert block".to_string())
        })?;
        let discr = discr.into_struct_value();
        let discr_len = self
            .builder
            .build_extract_value(discr, 0, "str_len")
            .map_err(|error| BackendError::Llvm(error.to_string()))?
            .into_int_value();
        let discr_ptr = self
            .builder
            .build_extract_value(discr, 1, "str_ptr")
            .map_err(|error| BackendError::Llvm(error.to_string()))?
            .into_pointer_value();
        let mut next_block = default_block;

        for (index, (constant, target)) in arms.iter().enumerate().rev() {
            let Constant::String(value) = constant else {
                return Err(BackendError::InvalidMir(
                    "string match arm expected string constant".to_string(),
                ));
            };
            let check_block = self
                .module
                .context
                .append_basic_block(self.llvm_function, &format!("str_match_check_{index}"));
            let compare_block = self
                .module
                .context
                .append_basic_block(self.llvm_function, &format!("str_match_cmp_{index}"));

            self.builder.position_at_end(check_block);
            let (expected_len, expected_ptr) = self.build_string_literal_parts(value)?;
            let len_matches = self
                .builder
                .build_int_compare(inkwell::IntPredicate::EQ, discr_len, expected_len, "len_eq")
                .map_err(|error| BackendError::Llvm(error.to_string()))?;
            self.builder
                .build_conditional_branch(len_matches, compare_block, next_block)
                .map_err(|error| BackendError::Llvm(error.to_string()))?;

            self.builder.position_at_end(compare_block);
            let memcmp = self.module.get_or_declare_memcmp();
            let compared = self
                .builder
                .build_call(
                    memcmp,
                    &[discr_ptr.into(), expected_ptr.into(), expected_len.into()],
                    "memcmp",
                )
                .map_err(|error| BackendError::Llvm(error.to_string()))?
                .try_as_basic_value()
                .basic()
                .ok_or_else(|| {
                    BackendError::InvalidMir("memcmp did not return a value".to_string())
                })?
                .into_int_value();
            let is_equal = self
                .builder
                .build_int_compare(
                    inkwell::IntPredicate::EQ,
                    compared,
                    self.context().i32_type().const_zero(),
                    "str_eq",
                )
                .map_err(|error| BackendError::Llvm(error.to_string()))?;
            self.builder
                .build_conditional_branch(is_equal, self.block(*target)?, next_block)
                .map_err(|error| BackendError::Llvm(error.to_string()))?;

            next_block = check_block;
        }

        self.builder.position_at_end(entry);
        self.builder
            .build_unconditional_branch(next_block)
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        Ok(())
    }

    fn build_string_literal_parts(
        &self,
        value: &str,
    ) -> Result<(IntValue<'ctx>, PointerValue<'ctx>), BackendError> {
        let literal = self
            .lower_constant(&Constant::String(value.to_string()), Some(&Type::String))?
            .into_struct_value();
        let len = self
            .builder
            .build_extract_value(literal, 0, "literal_len")
            .map_err(|error| BackendError::Llvm(error.to_string()))?
            .into_int_value();
        let ptr = self
            .builder
            .build_extract_value(literal, 1, "literal_ptr")
            .map_err(|error| BackendError::Llvm(error.to_string()))?
            .into_pointer_value();
        Ok((len, ptr))
    }

    pub(super) fn lower_operand(
        &mut self,
        operand: &Operand,
    ) -> Result<BasicValueEnum<'ctx>, BackendError> {
        self.lower_operand_with_type(operand, None)
    }

    pub(super) fn lower_operand_with_type(
        &mut self,
        operand: &Operand,
        expected_ty: Option<&Type>,
    ) -> Result<BasicValueEnum<'ctx>, BackendError> {
        match operand {
            Operand::Const(constant) => self.lower_constant(constant, expected_ty),
            Operand::Copy(place) => {
                let ptr = self.lower_place_ptr(place)?;
                let actual_ty = self.place_type(place)?;
                let value = self.load_value(ptr, &actual_ty, "load")?;
                self.coerce_loaded_value(value, &actual_ty, expected_ty)
            }
        }
    }

    pub(super) fn lower_operand_with_llvm_type(
        &mut self,
        operand: &Operand,
        expected_ty: BasicTypeEnum<'ctx>,
    ) -> Result<BasicValueEnum<'ctx>, BackendError> {
        let value = match operand {
            Operand::Const(constant) => {
                self.lower_constant_with_llvm_type(constant, expected_ty)?
            }
            Operand::Copy(_) => self.lower_operand(operand)?,
        };
        self.coerce_value_to_llvm_type(value, expected_ty)
    }

    pub(super) fn lower_extern_split_arg(
        &mut self,
        operand: &Operand,
        operand_ty: &Type,
        coercion_ty: StructType<'ctx>,
        field_types: &[BasicTypeEnum<'ctx>],
    ) -> Result<BasicValueEnum<'ctx>, BackendError> {
        if let Some(packed) =
            self.try_lower_homogeneous_f32_split_arg(operand, operand_ty, coercion_ty, field_types)?
        {
            return Ok(BasicValueEnum::from(packed));
        }

        self.lower_operand_with_llvm_type(operand, coercion_ty.into())
    }

    fn try_lower_homogeneous_f32_split_arg(
        &mut self,
        operand: &Operand,
        operand_ty: &Type,
        coercion_ty: StructType<'ctx>,
        field_types: &[BasicTypeEnum<'ctx>],
    ) -> Result<Option<StructValue<'ctx>>, BackendError> {
        let Type::Aggregate(aggregate) = operand_ty else {
            return Ok(None);
        };
        let shape = mir_struct_shape(self.module.mir, aggregate).ok_or_else(|| {
            BackendError::InvalidMir(format!("missing MIR struct shape for `{}`", aggregate.name))
        })?;
        if !shape
            .field_types
            .iter()
            .all(|field| matches!(field, Type::F32))
        {
            return Ok(None);
        }
        if shape.field_types.len() != field_types.len() * 2 {
            return Ok(None);
        }
        if !field_types
            .iter()
            .all(|field_ty| *field_ty == self.context().f32_type().vec_type(2).into())
        {
            return Ok(None);
        }

        let aggregate_value = self.lower_operand(operand)?.into_struct_value();
        let mut packed_value = coercion_ty.get_undef();
        let lane_index_ty = self.context().i32_type();

        for (pair_index, field_ty) in field_types.iter().enumerate() {
            let vector_ty = field_ty.into_vector_type();
            let base_index = pair_index * 2;
            let first_lane = self
                .builder
                .build_extract_value(
                    aggregate_value,
                    crate::llvm_index(base_index, "ABI f32 lane index")?,
                    "abi_f32_lane0",
                )
                .map_err(|error| BackendError::Llvm(error.to_string()))?
                .into_float_value();
            let second_lane = self
                .builder
                .build_extract_value(
                    aggregate_value,
                    crate::llvm_index(base_index + 1, "ABI f32 lane index")?,
                    "abi_f32_lane1",
                )
                .map_err(|error| BackendError::Llvm(error.to_string()))?
                .into_float_value();

            let vector_value = self
                .builder
                .build_insert_element(
                    vector_ty.get_undef(),
                    first_lane,
                    lane_index_ty.const_int(0, false),
                    "abi_f32_pair0",
                )
                .map_err(|error| BackendError::Llvm(error.to_string()))?;
            let vector_value = self
                .builder
                .build_insert_element(
                    vector_value,
                    second_lane,
                    lane_index_ty.const_int(1, false),
                    "abi_f32_pair1",
                )
                .map_err(|error| BackendError::Llvm(error.to_string()))?;

            packed_value = self
                .builder
                .build_insert_value(
                    packed_value,
                    vector_value,
                    crate::llvm_index(pair_index, "ABI register pair index")?,
                    "abi_f32_split_pack",
                )
                .map_err(|error| BackendError::Llvm(error.to_string()))?
                .into_struct_value();
        }

        Ok(Some(packed_value))
    }

    pub(super) fn coerce_value_to_llvm_type(
        &mut self,
        value: BasicValueEnum<'ctx>,
        expected_ty: BasicTypeEnum<'ctx>,
    ) -> Result<BasicValueEnum<'ctx>, BackendError> {
        let actual_ty = value.get_type();
        if actual_ty == expected_ty {
            return Ok(value);
        }
        if actual_ty.is_int_type() && expected_ty.is_int_type() {
            let cast = self
                .builder
                .build_int_cast(
                    value.into_int_value(),
                    expected_ty.into_int_type(),
                    "abi_int_cast",
                )
                .map_err(|error| BackendError::Llvm(error.to_string()))?;
            return Ok(cast.into());
        }
        self.reinterpret_value_to_llvm_type(value, expected_ty)
    }

    fn reinterpret_value_to_llvm_type(
        &mut self,
        value: BasicValueEnum<'ctx>,
        expected_ty: BasicTypeEnum<'ctx>,
    ) -> Result<BasicValueEnum<'ctx>, BackendError> {
        let actual_ty = value.get_type();
        let actual_size = self
            .module
            .target_data
            .get_store_size(&actual_ty.as_any_type_enum());
        let expected_size = self
            .module
            .target_data
            .get_store_size(&expected_ty.as_any_type_enum());
        if actual_size != expected_size {
            return Err(BackendError::InvalidMir(format!(
                "cannot reinterpret LLVM value from `{}` ({} bytes) to `{}` ({} bytes)",
                actual_ty.print_to_string().to_string(),
                actual_size,
                expected_ty.print_to_string().to_string(),
                expected_size
            )));
        }

        let slot = self
            .builder
            .build_alloca(expected_ty, "abi_coerce_slot")
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        self.builder
            .build_store(slot, value)
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        self.builder
            .build_load(expected_ty, slot, "abi_coerce_load")
            .map_err(|error| BackendError::Llvm(error.to_string()))
    }
}
