use std::collections::HashMap;
use std::sync::Arc;

use inkwell::{
    AddressSpace, OptimizationLevel,
    basic_block::BasicBlock,
    builder::Builder,
    context::Context,
    module::Module,
    targets::{
        CodeModel, FileType, InitializationConfig, RelocMode, Target as LlvmTarget, TargetMachine,
    },
    types::{BasicMetadataTypeEnum, BasicType, BasicTypeEnum, StructType},
    values::{BasicMetadataValueEnum, BasicValueEnum, FunctionValue, IntValue, PointerValue},
};
use ysa_mir::{
    BasicBlockId, CompareOp, Constant, MirFunction, MirModule, Operand, Place, Projection, Rvalue,
    Statement, Terminator,
};
use ysa_sema::{BinaryOp, Type};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BackendError {
    Unsupported(String),
    InvalidMir(String),
    Llvm(String),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum TargetArch {
    X86_64,
    Aarch64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum TargetOs {
    Linux,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Target {
    pub arch: TargetArch,
    pub os: TargetOs,
}

impl Target {
    pub const LINUX_X86_64: Self = Self {
        arch: TargetArch::X86_64,
        os: TargetOs::Linux,
    };

    pub const LINUX_AARCH64: Self = Self {
        arch: TargetArch::Aarch64,
        os: TargetOs::Linux,
    };

    pub fn llvm_triple(self) -> &'static str {
        match self {
            Self::LINUX_X86_64 => "x86_64-unknown-linux-gnu",
            Self::LINUX_AARCH64 => "aarch64-unknown-linux-gnu",
        }
    }

    pub fn object_extension(self) -> &'static str {
        match self.os {
            TargetOs::Linux => "o",
        }
    }

    pub fn executable_extension(self) -> &'static str {
        match self.os {
            TargetOs::Linux => "",
        }
    }

    pub fn pointer_size(self) -> u64 {
        match self.arch {
            TargetArch::X86_64 | TargetArch::Aarch64 => 8,
        }
    }

    pub fn qemu_binary(self) -> Option<&'static str> {
        match self {
            Self::LINUX_X86_64 => None,
            Self::LINUX_AARCH64 => Some("qemu-aarch64"),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CodegenOptions {
    pub target: Target,
    pub emit_ir: bool,
    pub optimize: bool,
    pub llvm: LlvmTargetOptions,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LlvmTargetOptions {
    pub cpu: String,
    pub features: Vec<String>,
    pub reloc_model: LlvmRelocationModel,
    pub code_model: LlvmCodeModel,
}

impl Default for LlvmTargetOptions {
    fn default() -> Self {
        Self {
            cpu: "generic".to_string(),
            features: Vec::new(),
            reloc_model: LlvmRelocationModel::Default,
            code_model: LlvmCodeModel::Default,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LlvmRelocationModel {
    Default,
    Static,
    Pic,
    DynamicNoPic,
}

impl LlvmRelocationModel {
    fn into_inkwell(self) -> RelocMode {
        match self {
            Self::Default => RelocMode::Default,
            Self::Static => RelocMode::Static,
            Self::Pic => RelocMode::PIC,
            Self::DynamicNoPic => RelocMode::DynamicNoPic,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LlvmCodeModel {
    Default,
    Small,
    Kernel,
    Medium,
    Large,
}

impl LlvmCodeModel {
    fn into_inkwell(self) -> CodeModel {
        match self {
            Self::Default => CodeModel::Default,
            Self::Small => CodeModel::Small,
            Self::Kernel => CodeModel::Kernel,
            Self::Medium => CodeModel::Medium,
            Self::Large => CodeModel::Large,
        }
    }
}

impl Default for CodegenOptions {
    fn default() -> Self {
        Self {
            target: Target::LINUX_X86_64,
            emit_ir: false,
            optimize: false,
            llvm: LlvmTargetOptions::default(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExecutionPlan {
    pub program: String,
    pub args: Vec<String>,
}

pub const ENTRY_WRAPPER_NAME: &str = "ysa_main_entry";

impl ExecutionPlan {
    pub fn for_binary(target: Target, path: impl Into<String>) -> Self {
        let path = path.into();
        match target.qemu_binary() {
            Some(qemu) => Self {
                program: qemu.to_string(),
                args: vec![path],
            },
            None => Self {
                program: path,
                args: Vec::new(),
            },
        }
    }
}

pub fn emit_llvm_ir(module: &MirModule, options: &CodegenOptions) -> Result<String, BackendError> {
    initialize_llvm();
    let context = Context::create();
    let target_machine = create_target_machine(options.target, options.optimize, &options.llvm)?;
    let llvm_module = lower_module(&context, module, &target_machine, options.target)?;
    Ok(llvm_module.print_to_string().to_string())
}

pub fn emit_object(module: &MirModule, options: &CodegenOptions) -> Result<Vec<u8>, BackendError> {
    initialize_llvm();
    let context = Context::create();
    let target_machine = create_target_machine(options.target, options.optimize, &options.llvm)?;
    let llvm_module = lower_module(&context, module, &target_machine, options.target)?;
    let buffer = target_machine
        .write_to_memory_buffer(&llvm_module, FileType::Object)
        .map_err(|error| BackendError::Llvm(error.to_string()))?;
    Ok(buffer.as_slice().to_vec())
}

fn initialize_llvm() {
    LlvmTarget::initialize_x86(&InitializationConfig::default());
    LlvmTarget::initialize_aarch64(&InitializationConfig::default());
}

fn create_target_machine(
    target: Target,
    optimize: bool,
    llvm_options: &LlvmTargetOptions,
) -> Result<TargetMachine, BackendError> {
    let triple = inkwell::targets::TargetTriple::create(target.llvm_triple());
    let llvm_target =
        LlvmTarget::from_triple(&triple).map_err(|error| BackendError::Llvm(error.to_string()))?;
    let optimization = if optimize {
        OptimizationLevel::Default
    } else {
        OptimizationLevel::None
    };
    llvm_target
        .create_target_machine(
            &triple,
            &llvm_options.cpu,
            &llvm_options.features.join(","),
            optimization,
            llvm_options.reloc_model.into_inkwell(),
            llvm_options.code_model.into_inkwell(),
        )
        .ok_or_else(|| {
            BackendError::Llvm(format!(
                "failed to create LLVM target machine for `{}`",
                target.llvm_triple()
            ))
        })
}

fn lower_module<'ctx>(
    context: &'ctx Context,
    mir: &MirModule,
    target_machine: &TargetMachine,
    target: Target,
) -> Result<Module<'ctx>, BackendError> {
    let module_name = mir.source_path.as_deref().unwrap_or("ysa");
    let llvm_module = context.create_module(module_name);
    llvm_module.set_triple(&inkwell::targets::TargetTriple::create(
        target.llvm_triple(),
    ));
    llvm_module.set_data_layout(&target_machine.get_target_data().get_data_layout());

    let builder = context.create_builder();
    {
        let mut lowerer = ModuleLowerer::new(context, builder, &llvm_module, mir)?;
        lowerer.declare_functions()?;
        lowerer.define_structs()?;
        lowerer.lower_functions()?;
        lowerer.define_entry_wrapper()?;
    }
    llvm_module
        .verify()
        .map_err(|error| BackendError::Llvm(error.to_string()))?;
    Ok(llvm_module)
}

struct ModuleLowerer<'ctx, 'mir, 'm> {
    context: &'ctx Context,
    builder: Builder<'ctx>,
    module: &'m Module<'ctx>,
    mir: &'mir MirModule,
    struct_types: HashMap<String, StructType<'ctx>>,
    function_values: HashMap<String, FunctionValue<'ctx>>,
}

struct FunctionLowerer<'ctx, 'a, 'mir, 'm> {
    module: &'a ModuleLowerer<'ctx, 'mir, 'm>,
    builder: &'a Builder<'ctx>,
    function: &'mir MirFunction,
    llvm_function: FunctionValue<'ctx>,
    blocks: Vec<BasicBlock<'ctx>>,
    locals: Vec<PointerValue<'ctx>>,
}

impl<'ctx, 'mir, 'm> ModuleLowerer<'ctx, 'mir, 'm> {
    fn new(
        context: &'ctx Context,
        builder: Builder<'ctx>,
        module: &'m Module<'ctx>,
        mir: &'mir MirModule,
    ) -> Result<Self, BackendError> {
        let mut struct_types = HashMap::new();
        for name in mir.structs.keys() {
            struct_types.insert(name.clone(), context.opaque_struct_type(name));
        }
        Ok(Self {
            context,
            builder,
            module,
            mir,
            struct_types,
            function_values: HashMap::new(),
        })
    }

    fn declare_functions(&mut self) -> Result<(), BackendError> {
        for function in &self.mir.functions {
            let param_types = function
                .locals
                .iter()
                .take(function.param_count)
                .map(|local| self.lower_basic_type(&local.ty))
                .collect::<Result<Vec<_>, _>>()?;
            let param_types = param_types
                .iter()
                .copied()
                .map(BasicMetadataTypeEnum::from)
                .collect::<Vec<_>>();
            let fn_type = match self.lower_return_type(&function.return_type)? {
                Some(return_ty) => return_ty.fn_type(&param_types, false),
                None => self.context.void_type().fn_type(&param_types, false),
            };
            let llvm_function = self
                .module
                .add_function(&function.canonical_name, fn_type, None);
            self.function_values
                .insert(function.canonical_name.clone(), llvm_function);
        }
        Ok(())
    }

    fn define_structs(&mut self) -> Result<(), BackendError> {
        for (name, shape) in &self.mir.structs {
            let field_types = shape
                .field_types
                .iter()
                .map(|ty| self.lower_basic_type(ty))
                .collect::<Result<Vec<_>, _>>()?;
            let struct_type = self.struct_types.get(name).copied().ok_or_else(|| {
                BackendError::InvalidMir(format!("missing LLVM struct placeholder for `{name}`"))
            })?;
            struct_type.set_body(&field_types, false);
        }
        Ok(())
    }

    fn lower_functions(&self) -> Result<(), BackendError> {
        for function in &self.mir.functions {
            let llvm_function = self
                .function_values
                .get(&function.canonical_name)
                .copied()
                .ok_or_else(|| {
                    BackendError::InvalidMir(format!(
                        "missing declared LLVM function for `{}`",
                        function.canonical_name
                    ))
                })?;
            let mut lowerer = FunctionLowerer::new(self, function, llvm_function)?;
            lowerer.lower()?;
        }
        Ok(())
    }

    fn define_entry_wrapper(&self) -> Result<(), BackendError> {
        let Some(main) = self
            .mir
            .functions
            .iter()
            .find(|function| function.name == "main")
        else {
            return Ok(());
        };
        if main.param_count > 1 {
            return Err(BackendError::Unsupported(
                "native entry wrapper currently supports only `main()` or `main(args: []string)`"
                    .to_string(),
            ));
        }
        if main.param_count == 1
            && !matches!(
                main.locals.first().map(|local| &local.ty),
                Some(Type::Slice(element)) if matches!(element.as_ref(), Type::String)
            )
        {
            return Err(BackendError::Unsupported(
                "native entry wrapper only supports a single `[]string` argument".to_string(),
            ));
        }
        let wrapped = self
            .function_values
            .get(&main.canonical_name)
            .copied()
            .ok_or_else(|| {
                BackendError::InvalidMir(format!(
                    "missing declared LLVM function for entry `{}`",
                    main.canonical_name
                ))
            })?;
        let wrapper_params = main
            .locals
            .iter()
            .take(main.param_count)
            .map(|local| self.lower_basic_type(&local.ty))
            .collect::<Result<Vec<_>, _>>()?;
        let wrapper_param_types = wrapper_params
            .iter()
            .copied()
            .map(BasicMetadataTypeEnum::from)
            .collect::<Vec<_>>();
        let fn_type = match self.lower_return_type(&main.return_type)? {
            Some(return_ty) => return_ty.fn_type(&wrapper_param_types, false),
            None => self
                .context
                .void_type()
                .fn_type(&wrapper_param_types, false),
        };
        let wrapper = self.module.add_function(ENTRY_WRAPPER_NAME, fn_type, None);
        let entry = self.context.append_basic_block(wrapper, "entry");
        let builder = self.context.create_builder();
        builder.position_at_end(entry);
        let args = wrapper
            .get_param_iter()
            .map(Into::into)
            .collect::<Vec<BasicMetadataValueEnum<'ctx>>>();
        let call = builder
            .build_call(wrapped, &args, "entry_call")
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        match main.return_type {
            Type::Unit => {
                builder
                    .build_return(None)
                    .map_err(|error| BackendError::Llvm(error.to_string()))?;
            }
            _ => {
                let value = call.try_as_basic_value().basic().ok_or_else(|| {
                    BackendError::InvalidMir(
                        "entry wrapper call did not produce a return value".to_string(),
                    )
                })?;
                builder
                    .build_return(Some(&value))
                    .map_err(|error| BackendError::Llvm(error.to_string()))?;
            }
        }
        Ok(())
    }

    fn lower_basic_type(&self, ty: &Type) -> Result<BasicTypeEnum<'ctx>, BackendError> {
        match ty {
            Type::Bool => Ok(self.context.bool_type().into()),
            Type::I8 | Type::U8 => Ok(self.context.i8_type().into()),
            Type::I16 | Type::U16 => Ok(self.context.i16_type().into()),
            Type::I32 | Type::U32 => Ok(self.context.i32_type().into()),
            Type::I64 | Type::U64 | Type::Isize | Type::Usize | Type::ConstInt => {
                Ok(self.context.i64_type().into())
            }
            Type::F32 => Ok(self.context.f32_type().into()),
            Type::F64 => Ok(self.context.f64_type().into()),
            Type::Pointer { .. } => Ok(self.context.ptr_type(AddressSpace::default()).into()),
            Type::Slice(_element) => {
                let len = self.context.i64_type().into();
                let ptr = self.context.ptr_type(AddressSpace::default()).into();
                Ok(self.context.struct_type(&[len, ptr], false).into())
            }
            Type::String => {
                let len = self.context.i64_type().into();
                let ptr = self.context.ptr_type(AddressSpace::default()).into();
                Ok(self.context.struct_type(&[len, ptr], false).into())
            }
            Type::Struct(name) => self
                .struct_types
                .get(name)
                .copied()
                .map(Into::into)
                .ok_or_else(|| {
                    BackendError::InvalidMir(format!("missing struct shape for `{name}`"))
                }),
            Type::Unit => Err(BackendError::Unsupported(
                "unit is not a first-class basic type".to_string(),
            )),
            Type::Type => Err(BackendError::Unsupported(
                "cannot lower builtin `type` to LLVM".to_string(),
            )),
            Type::Module(_) => Err(BackendError::Unsupported(
                "cannot lower module values to LLVM".to_string(),
            )),
            Type::Unknown => Err(BackendError::InvalidMir(
                "cannot lower unknown type to LLVM".to_string(),
            )),
        }
    }

    fn lower_return_type(&self, ty: &Type) -> Result<Option<BasicTypeEnum<'ctx>>, BackendError> {
        match ty {
            Type::Unit => Ok(None),
            _ => self.lower_basic_type(ty).map(Some),
        }
    }

    fn is_signed_int(&self, ty: &Type) -> bool {
        matches!(
            ty,
            Type::I8 | Type::I16 | Type::I32 | Type::I64 | Type::Isize | Type::ConstInt
        )
    }

    fn bit_width(&self, ty: &Type) -> Result<u32, BackendError> {
        match ty {
            Type::Bool => Ok(1),
            Type::I8 | Type::U8 => Ok(8),
            Type::I16 | Type::U16 => Ok(16),
            Type::I32 | Type::U32 => Ok(32),
            Type::I64 | Type::U64 | Type::Isize | Type::Usize | Type::ConstInt => Ok(64),
            other => Err(BackendError::Unsupported(format!(
                "bit width is not defined for `{}`",
                display_type(other)
            ))),
        }
    }

    fn integer_type_for(&self, ty: &Type) -> Result<inkwell::types::IntType<'ctx>, BackendError> {
        match ty {
            Type::Bool => Ok(self.context.bool_type()),
            Type::I8 | Type::U8 => Ok(self.context.i8_type()),
            Type::I16 | Type::U16 => Ok(self.context.i16_type()),
            Type::I32 | Type::U32 => Ok(self.context.i32_type()),
            Type::I64 | Type::U64 | Type::Isize | Type::Usize | Type::ConstInt => {
                Ok(self.context.i64_type())
            }
            other => Err(BackendError::Unsupported(format!(
                "integer lowering is not implemented for `{}`",
                display_type(other)
            ))),
        }
    }

    fn get_or_declare_trap(&self) -> FunctionValue<'ctx> {
        if let Some(function) = self.module.get_function("llvm.trap") {
            return function;
        }
        let fn_type = self.context.void_type().fn_type(&[], false);
        self.module.add_function("llvm.trap", fn_type, None)
    }

    fn get_or_declare_overflow_intrinsic(
        &self,
        ty: &Type,
        op: BinaryOp,
    ) -> Result<FunctionValue<'ctx>, BackendError> {
        let width = self.bit_width(ty)?;
        let prefix = match op {
            BinaryOp::Add => {
                if self.is_signed_int(ty) {
                    "llvm.sadd.with.overflow"
                } else {
                    "llvm.uadd.with.overflow"
                }
            }
            BinaryOp::Sub => {
                if self.is_signed_int(ty) {
                    "llvm.ssub.with.overflow"
                } else {
                    "llvm.usub.with.overflow"
                }
            }
            BinaryOp::Mul => {
                if self.is_signed_int(ty) {
                    "llvm.smul.with.overflow"
                } else {
                    "llvm.umul.with.overflow"
                }
            }
            other => {
                return Err(BackendError::InvalidMir(format!(
                    "overflow intrinsic requested for non-overflow op `{}`",
                    op_name(other)
                )));
            }
        };
        let name = format!("{prefix}.i{width}");
        if let Some(function) = self.module.get_function(&name) {
            return Ok(function);
        }
        let int_type = self.integer_type_for(ty)?;
        let result_type = self
            .context
            .struct_type(&[int_type.into(), self.context.bool_type().into()], false);
        let fn_type = result_type.fn_type(&[int_type.into(), int_type.into()], false);
        Ok(self.module.add_function(&name, fn_type, None))
    }

    fn get_or_declare_memcmp(&self) -> FunctionValue<'ctx> {
        if let Some(function) = self.module.get_function("memcmp") {
            return function;
        }
        let ptr = self.context.ptr_type(AddressSpace::default());
        let size = self.context.i64_type();
        let fn_type = self
            .context
            .i32_type()
            .fn_type(&[ptr.into(), ptr.into(), size.into()], false);
        self.module.add_function("memcmp", fn_type, None)
    }
}

impl<'ctx, 'a, 'mir, 'm> FunctionLowerer<'ctx, 'a, 'mir, 'm> {
    fn new(
        module: &'a ModuleLowerer<'ctx, 'mir, 'm>,
        function: &'mir MirFunction,
        llvm_function: FunctionValue<'ctx>,
    ) -> Result<Self, BackendError> {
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
        let mut locals = Vec::with_capacity(function.locals.len());
        for local in &function.locals {
            let alloca = entry_builder
                .build_alloca(module.lower_basic_type(&local.ty)?, &local.name)
                .map_err(|error| BackendError::Llvm(error.to_string()))?;
            locals.push(alloca);
        }
        for (index, param) in llvm_function.get_param_iter().enumerate() {
            let ptr = locals.get(index).copied().ok_or_else(|| {
                BackendError::InvalidMir(format!(
                    "parameter {} missing local storage in `{}`",
                    index, function.canonical_name
                ))
            })?;
            entry_builder
                .build_store(ptr, param)
                .map_err(|error| BackendError::Llvm(error.to_string()))?;
        }
        Ok(Self {
            module,
            builder: &module.builder,
            function,
            llvm_function,
            blocks,
            locals,
        })
    }

    fn lower(&mut self) -> Result<(), BackendError> {
        for block in &self.function.blocks {
            let llvm_block = self.block(block.id)?;
            self.builder.position_at_end(llvm_block);
            for statement in &block.statements {
                self.lower_statement(statement)?;
            }
            if self
                .builder
                .get_insert_block()
                .and_then(|block| block.get_terminator())
                .is_none()
            {
                self.lower_terminator(&block.terminator)?;
            }
        }
        Ok(())
    }

    fn lower_statement(&mut self, statement: &Statement) -> Result<(), BackendError> {
        match statement {
            Statement::Assign { target, value, .. } => {
                let ptr = self.lower_place_ptr(target)?;
                let target_ty = self.place_type(target)?;
                let value = self.lower_rvalue(value, Some(&target_ty))?;
                self.builder
                    .build_store(ptr, value)
                    .map_err(|error| BackendError::Llvm(error.to_string()))?;
                Ok(())
            }
            Statement::Eval { value, .. } => match value {
                Rvalue::Call {
                    ty: Type::Unit,
                    callee,
                    args,
                    ..
                } => {
                    let function = self
                        .module
                        .function_values
                        .get(callee)
                        .copied()
                        .ok_or_else(|| {
                            BackendError::InvalidMir(format!("missing declared callee `{callee}`"))
                        })?;
                    let args = args
                        .iter()
                        .enumerate()
                        .map(|(index, operand)| {
                            let param_ty = function
                                .get_nth_param(index as u32)
                                .ok_or_else(|| {
                                    BackendError::InvalidMir(format!(
                                        "missing LLVM param {} for `{callee}`",
                                        index
                                    ))
                                })?
                                .get_type();
                            self.lower_operand_with_llvm_type(operand, param_ty)
                                .map(Into::into)
                        })
                        .collect::<Result<Vec<BasicMetadataValueEnum<'ctx>>, _>>()?;
                    let _ = self
                        .builder
                        .build_call(function, &args, "call")
                        .map_err(|error| BackendError::Llvm(error.to_string()))?;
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
        match terminator {
            Terminator::Return {
                value: Some(value), ..
            } => {
                let value =
                    self.lower_operand_with_type(value, Some(&self.function.return_type))?;
                self.builder
                    .build_return(Some(&value))
                    .map_err(|error| BackendError::Llvm(error.to_string()))?;
                Ok(())
            }
            Terminator::Return { value: None, .. } => {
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
                                self.lower_switch_constant(&discr.get_type(), constant)?;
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

    fn lower_switch_constant(
        &self,
        discr_ty: &inkwell::types::IntType<'ctx>,
        constant: &Constant,
    ) -> Result<IntValue<'ctx>, BackendError> {
        match constant {
            Constant::Int(value) => Ok(discr_ty.const_int(*value as u64, true)),
            Constant::Bool(value) => Ok(discr_ty.const_int(u64::from(*value), false)),
            Constant::String(_) => Err(BackendError::Unsupported(
                "string `match` lowering to LLVM is not implemented yet".to_string(),
            )),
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

    fn lower_rvalue(
        &mut self,
        rvalue: &Rvalue,
        expected_ty: Option<&Type>,
    ) -> Result<BasicValueEnum<'ctx>, BackendError> {
        match rvalue {
            Rvalue::Use { operand, ty, .. } => self.lower_operand_with_type(
                operand,
                match (ty, expected_ty) {
                    (Type::ConstInt, Some(expected_ty)) => Some(expected_ty),
                    _ => Some(ty),
                },
            ),
            Rvalue::Binary {
                ty, lhs, op, rhs, ..
            } => self.lower_binary(ty, *op, lhs, rhs),
            Rvalue::Compare {
                ty, lhs, op, rhs, ..
            } => self.lower_compare(ty, *op, lhs, rhs),
            Rvalue::AggregateStruct { ty, fields, .. } => {
                let Type::Struct(name) = ty else {
                    return Err(BackendError::InvalidMir(
                        "aggregate struct rvalue must carry a struct type".to_string(),
                    ));
                };
                let struct_ty = self.module.struct_types.get(name).copied().ok_or_else(|| {
                    BackendError::InvalidMir(format!("missing LLVM struct type for `{name}`"))
                })?;
                let shape = self.module.mir.structs.get(name).ok_or_else(|| {
                    BackendError::InvalidMir(format!("missing MIR struct shape for `{name}`"))
                })?;
                let mut aggregate = struct_ty.get_undef();
                for (index, operand) in fields.iter().enumerate() {
                    let field_ty = shape.field_types.get(index).ok_or_else(|| {
                        BackendError::InvalidMir(format!(
                            "field index {} out of bounds for `{name}`",
                            index
                        ))
                    })?;
                    let field = self.lower_operand_with_type(operand, Some(field_ty))?;
                    aggregate = self
                        .builder
                        .build_insert_value(aggregate, field, index as u32, "insert_field")
                        .map_err(|error| BackendError::Llvm(error.to_string()))?
                        .into_struct_value();
                }
                Ok(aggregate.into())
            }
            Rvalue::AddressOf { place, .. } => Ok(self.lower_place_ptr(place)?.into()),
            Rvalue::Call {
                ty, callee, args, ..
            } => {
                let function = self
                    .module
                    .function_values
                    .get(callee)
                    .copied()
                    .ok_or_else(|| {
                        BackendError::InvalidMir(format!("missing declared callee `{callee}`"))
                    })?;
                let args = args
                    .iter()
                    .enumerate()
                    .map(|(index, operand)| {
                        let param_ty = function
                            .get_nth_param(index as u32)
                            .ok_or_else(|| {
                                BackendError::InvalidMir(format!(
                                    "missing LLVM param {} for `{callee}`",
                                    index
                                ))
                            })?
                            .get_type();
                        self.lower_operand_with_llvm_type(operand, param_ty)
                            .map(Into::into)
                    })
                    .collect::<Result<Vec<BasicMetadataValueEnum<'ctx>>, _>>()?;
                let call = self
                    .builder
                    .build_call(function, &args, "call")
                    .map_err(|error| BackendError::Llvm(error.to_string()))?;
                match ty {
                    Type::Unit => Err(BackendError::InvalidMir(
                        "unit-returning call cannot appear in an rvalue".to_string(),
                    )),
                    _ => call.try_as_basic_value().basic().ok_or_else(|| {
                        BackendError::InvalidMir(format!(
                            "non-unit call to `{callee}` did not produce a value"
                        ))
                    }),
                }
            }
            Rvalue::SliceIndex {
                element_ty,
                slice,
                index,
                ..
            } => self.lower_slice_index(element_ty, slice, index),
        }
    }

    fn lower_binary(
        &mut self,
        ty: &Type,
        op: BinaryOp,
        lhs: &Operand,
        rhs: &Operand,
    ) -> Result<BasicValueEnum<'ctx>, BackendError> {
        let lhs = self
            .lower_operand_with_type(lhs, Some(ty))?
            .into_int_value();
        let rhs = self
            .lower_operand_with_type(rhs, Some(ty))?
            .into_int_value();
        match op {
            BinaryOp::Add | BinaryOp::Sub | BinaryOp::Mul => {
                self.lower_checked_arithmetic(ty, op, lhs, rhs)
            }
            BinaryOp::Div | BinaryOp::Rem => self.lower_checked_division(ty, op, lhs, rhs),
            BinaryOp::AddWrap => Ok(self
                .builder
                .build_int_add(lhs, rhs, "add_wrap")
                .map_err(|error| BackendError::Llvm(error.to_string()))?
                .into()),
            BinaryOp::SubWrap => Ok(self
                .builder
                .build_int_sub(lhs, rhs, "sub_wrap")
                .map_err(|error| BackendError::Llvm(error.to_string()))?
                .into()),
            BinaryOp::MulWrap => Ok(self
                .builder
                .build_int_mul(lhs, rhs, "mul_wrap")
                .map_err(|error| BackendError::Llvm(error.to_string()))?
                .into()),
            BinaryOp::BitAnd => Ok(self
                .builder
                .build_and(lhs, rhs, "band")
                .map_err(|error| BackendError::Llvm(error.to_string()))?
                .into()),
            BinaryOp::BitOr => Ok(self
                .builder
                .build_or(lhs, rhs, "bor")
                .map_err(|error| BackendError::Llvm(error.to_string()))?
                .into()),
            BinaryOp::BitXor => Ok(self
                .builder
                .build_xor(lhs, rhs, "bxor")
                .map_err(|error| BackendError::Llvm(error.to_string()))?
                .into()),
            BinaryOp::BitShl => self.lower_wrapping_shift(ty, true, lhs, rhs),
            BinaryOp::BitShr => self.lower_wrapping_shift(ty, false, lhs, rhs),
        }
    }

    fn lower_compare(
        &mut self,
        ty: &Type,
        op: CompareOp,
        lhs: &Operand,
        rhs: &Operand,
    ) -> Result<BasicValueEnum<'ctx>, BackendError> {
        let lhs = self
            .lower_operand_with_type(lhs, Some(ty))?
            .into_int_value();
        let rhs = self
            .lower_operand_with_type(rhs, Some(ty))?
            .into_int_value();
        let predicate = if self.module.is_signed_int(ty) {
            match op {
                CompareOp::Lt => inkwell::IntPredicate::SLT,
                CompareOp::Le => inkwell::IntPredicate::SLE,
            }
        } else {
            match op {
                CompareOp::Lt => inkwell::IntPredicate::ULT,
                CompareOp::Le => inkwell::IntPredicate::ULE,
            }
        };
        Ok(self
            .builder
            .build_int_compare(predicate, lhs, rhs, "cmp")
            .map_err(|error| BackendError::Llvm(error.to_string()))?
            .into())
    }

    fn lower_slice_index(
        &mut self,
        element_ty: &Type,
        slice: &Operand,
        index: &Operand,
    ) -> Result<BasicValueEnum<'ctx>, BackendError> {
        let slice = self
            .lower_operand_with_type(slice, Some(&Type::Slice(Arc::new(element_ty.clone()))))?
            .into_struct_value();
        let ptr = self
            .builder
            .build_extract_value(slice, 1, "slice_ptr")
            .map_err(|error| BackendError::Llvm(error.to_string()))?
            .into_pointer_value();
        let index = self
            .lower_operand_with_type(index, Some(&Type::U64))?
            .into_int_value();
        let element_type = self.module.lower_basic_type(element_ty)?;
        let element_ptr = unsafe {
            self.builder
                .build_in_bounds_gep(element_type, ptr, &[index], "slice_index_ptr")
                .map_err(|error| BackendError::Llvm(error.to_string()))?
        };
        self.builder
            .build_load(element_type, element_ptr, "slice_index_load")
            .map_err(|error| BackendError::Llvm(error.to_string()))
    }

    fn lower_checked_arithmetic(
        &mut self,
        ty: &Type,
        op: BinaryOp,
        lhs: IntValue<'ctx>,
        rhs: IntValue<'ctx>,
    ) -> Result<BasicValueEnum<'ctx>, BackendError> {
        let intrinsic = self.module.get_or_declare_overflow_intrinsic(ty, op)?;
        let call = self
            .builder
            .build_call(intrinsic, &[lhs.into(), rhs.into()], "checked")
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        let result = call
            .try_as_basic_value()
            .basic()
            .ok_or_else(|| BackendError::InvalidMir("overflow intrinsic returned no value".into()))?
            .into_struct_value();
        let value = self
            .builder
            .build_extract_value(result, 0, "value")
            .map_err(|error| BackendError::Llvm(error.to_string()))?
            .into_int_value();
        let overflow = self
            .builder
            .build_extract_value(result, 1, "overflow")
            .map_err(|error| BackendError::Llvm(error.to_string()))?
            .into_int_value();
        self.build_checked_trap(overflow, &format!("checked overflow in `{}`", op_name(op)))?;
        Ok(value.into())
    }

    fn lower_checked_division(
        &mut self,
        ty: &Type,
        op: BinaryOp,
        lhs: IntValue<'ctx>,
        rhs: IntValue<'ctx>,
    ) -> Result<BasicValueEnum<'ctx>, BackendError> {
        let int_ty = self.module.integer_type_for(ty)?;
        let is_zero = self
            .builder
            .build_int_compare(
                inkwell::IntPredicate::EQ,
                rhs,
                int_ty.const_zero(),
                "is_zero",
            )
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        self.build_checked_trap(is_zero, &format!("divide by zero in `{}`", op_name(op)))?;

        if self.module.is_signed_int(ty) {
            let min_value = int_ty.const_int(1_u64 << (self.module.bit_width(ty)? - 1), false);
            let neg_one = int_ty.const_all_ones();
            let lhs_is_min = self
                .builder
                .build_int_compare(inkwell::IntPredicate::EQ, lhs, min_value, "lhs_is_min")
                .map_err(|error| BackendError::Llvm(error.to_string()))?;
            let rhs_is_neg_one = self
                .builder
                .build_int_compare(inkwell::IntPredicate::EQ, rhs, neg_one, "rhs_is_neg_one")
                .map_err(|error| BackendError::Llvm(error.to_string()))?;
            let overflow = self
                .builder
                .build_and(lhs_is_min, rhs_is_neg_one, "div_overflow")
                .map_err(|error| BackendError::Llvm(error.to_string()))?;
            self.build_checked_trap(
                overflow,
                &format!("checked arithmetic overflow in `{}`", op_name(op)),
            )?;
        }

        let value = match op {
            BinaryOp::Div => {
                if self.module.is_signed_int(ty) {
                    self.builder
                        .build_int_signed_div(lhs, rhs, "sdiv")
                        .map_err(|error| BackendError::Llvm(error.to_string()))?
                } else {
                    self.builder
                        .build_int_unsigned_div(lhs, rhs, "udiv")
                        .map_err(|error| BackendError::Llvm(error.to_string()))?
                }
            }
            BinaryOp::Rem => {
                if self.module.is_signed_int(ty) {
                    self.builder
                        .build_int_signed_rem(lhs, rhs, "srem")
                        .map_err(|error| BackendError::Llvm(error.to_string()))?
                } else {
                    self.builder
                        .build_int_unsigned_rem(lhs, rhs, "urem")
                        .map_err(|error| BackendError::Llvm(error.to_string()))?
                }
            }
            other => {
                return Err(BackendError::InvalidMir(format!(
                    "non-division op `{}` reached division lowering",
                    op_name(other)
                )));
            }
        };
        Ok(value.into())
    }

    fn lower_wrapping_shift(
        &mut self,
        ty: &Type,
        left: bool,
        lhs: IntValue<'ctx>,
        rhs: IntValue<'ctx>,
    ) -> Result<BasicValueEnum<'ctx>, BackendError> {
        let width = self.module.bit_width(ty)?;
        let shift_ty = lhs.get_type();
        let mask = shift_ty.const_int(u64::from(width - 1), false);
        let rhs = if rhs.get_type() == shift_ty {
            rhs
        } else {
            self.builder
                .build_int_z_extend(rhs, shift_ty, "shift_zext")
                .map_err(|error| BackendError::Llvm(error.to_string()))?
        };
        let rhs = self
            .builder
            .build_and(rhs, mask, "shift_masked")
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        let value = if left {
            self.builder
                .build_left_shift(lhs, rhs, "shl")
                .map_err(|error| BackendError::Llvm(error.to_string()))?
        } else if self.module.is_signed_int(ty) {
            self.builder
                .build_right_shift(lhs, rhs, true, "ashr")
                .map_err(|error| BackendError::Llvm(error.to_string()))?
        } else {
            self.builder
                .build_right_shift(lhs, rhs, false, "lshr")
                .map_err(|error| BackendError::Llvm(error.to_string()))?
        };
        Ok(value.into())
    }

    fn build_checked_trap(
        &mut self,
        condition: IntValue<'ctx>,
        _message: &str,
    ) -> Result<(), BackendError> {
        let trap_block = self
            .module
            .context
            .append_basic_block(self.llvm_function, "checked_trap");
        let continue_block = self
            .module
            .context
            .append_basic_block(self.llvm_function, "checked_continue");
        self.builder
            .build_conditional_branch(condition, trap_block, continue_block)
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        self.builder.position_at_end(trap_block);
        let trap = self.module.get_or_declare_trap();
        self.builder
            .build_call(trap, &[], "trap")
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        self.builder
            .build_unreachable()
            .map_err(|error| BackendError::Llvm(error.to_string()))?;
        self.builder.position_at_end(continue_block);
        Ok(())
    }

    fn lower_operand(&mut self, operand: &Operand) -> Result<BasicValueEnum<'ctx>, BackendError> {
        self.lower_operand_with_type(operand, None)
    }

    fn lower_operand_with_type(
        &mut self,
        operand: &Operand,
        expected_ty: Option<&Type>,
    ) -> Result<BasicValueEnum<'ctx>, BackendError> {
        match operand {
            Operand::Const(constant) => self.lower_constant(constant, expected_ty),
            Operand::Copy(place) => {
                let ptr = self.lower_place_ptr(place)?;
                let actual_ty = self.place_type(place)?;
                let value = self
                    .builder
                    .build_load(self.module.lower_basic_type(&actual_ty)?, ptr, "load")
                    .map_err(|error| BackendError::Llvm(error.to_string()))?;
                self.coerce_loaded_value(value, &actual_ty, expected_ty)
            }
        }
    }

    fn lower_operand_with_llvm_type(
        &mut self,
        operand: &Operand,
        expected_ty: BasicTypeEnum<'ctx>,
    ) -> Result<BasicValueEnum<'ctx>, BackendError> {
        match operand {
            Operand::Const(constant) => self.lower_constant_with_llvm_type(constant, expected_ty),
            _ => self.lower_operand(operand),
        }
    }

    fn lower_constant(
        &self,
        constant: &Constant,
        expected_ty: Option<&Type>,
    ) -> Result<BasicValueEnum<'ctx>, BackendError> {
        match constant {
            Constant::Int(value) => {
                let int_ty = match expected_ty {
                    Some(ty) => self.module.integer_type_for(ty)?,
                    None => self.context().i64_type(),
                };
                Ok(int_ty.const_int(*value as u64, true).into())
            }
            Constant::Bool(value) => Ok(self
                .context()
                .bool_type()
                .const_int(u64::from(*value), false)
                .into()),
            Constant::String(value) => {
                let bytes = value.as_bytes();
                let array = self.context().const_string(bytes, true);
                let global = self
                    .module
                    .module
                    .add_global(array.get_type(), None, "str_literal");
                global.set_initializer(&array);
                global.set_constant(true);
                let len = self
                    .context()
                    .i64_type()
                    .const_int(bytes.len() as u64, false);
                let ptr = self
                    .builder
                    .build_pointer_cast(
                        global.as_pointer_value(),
                        self.context().ptr_type(AddressSpace::default()),
                        "str_ptr",
                    )
                    .map_err(|error| BackendError::Llvm(error.to_string()))?;
                let string_ty = self
                    .module
                    .lower_basic_type(&Type::String)?
                    .into_struct_type();
                let mut aggregate = string_ty.get_undef();
                aggregate = self
                    .builder
                    .build_insert_value(aggregate, len, 0, "str_len")
                    .map_err(|error| BackendError::Llvm(error.to_string()))?
                    .into_struct_value();
                aggregate = self
                    .builder
                    .build_insert_value(aggregate, ptr, 1, "str_ptr")
                    .map_err(|error| BackendError::Llvm(error.to_string()))?
                    .into_struct_value();
                Ok(aggregate.into())
            }
        }
    }

    fn lower_constant_with_llvm_type(
        &self,
        constant: &Constant,
        expected_ty: BasicTypeEnum<'ctx>,
    ) -> Result<BasicValueEnum<'ctx>, BackendError> {
        match constant {
            Constant::Int(value) => match expected_ty {
                BasicTypeEnum::IntType(int_ty) => Ok(int_ty.const_int(*value as u64, true).into()),
                other => Err(BackendError::InvalidMir(format!(
                    "integer constant lowered with non-integer LLVM type `{}`",
                    other.print_to_string()
                ))),
            },
            Constant::Bool(value) => match expected_ty {
                BasicTypeEnum::IntType(int_ty) => {
                    Ok(int_ty.const_int(u64::from(*value), false).into())
                }
                other => Err(BackendError::InvalidMir(format!(
                    "bool constant lowered with non-integer LLVM type `{}`",
                    other.print_to_string()
                ))),
            },
            Constant::String(_) => self.lower_constant(constant, Some(&Type::String)),
        }
    }

    fn coerce_loaded_value(
        &self,
        value: BasicValueEnum<'ctx>,
        actual_ty: &Type,
        expected_ty: Option<&Type>,
    ) -> Result<BasicValueEnum<'ctx>, BackendError> {
        let Some(expected_ty) = expected_ty else {
            return Ok(value);
        };
        if actual_ty == expected_ty {
            return Ok(value);
        }
        if matches!(actual_ty, Type::ConstInt)
            && matches!(
                expected_ty,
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
            )
        {
            let target_ty = self.module.integer_type_for(expected_ty)?;
            let value = self
                .builder
                .build_int_cast(value.into_int_value(), target_ty, "constint_cast")
                .map_err(|error| BackendError::Llvm(error.to_string()))?;
            return Ok(value.into());
        }
        Err(BackendError::InvalidMir(format!(
            "LLVM operand coercion from `{}` to `{}` is not implemented",
            display_type(actual_ty),
            display_type(expected_ty)
        )))
    }

    fn lower_place_ptr(&mut self, place: &Place) -> Result<PointerValue<'ctx>, BackendError> {
        let mut ptr = *self.locals.get(place.local.0 as usize).ok_or_else(|| {
            BackendError::InvalidMir(format!("invalid local id `{}`", place.local.0))
        })?;
        let mut current_ty = self
            .function
            .locals
            .get(place.local.0 as usize)
            .map(|local| local.ty.clone())
            .ok_or_else(|| {
                BackendError::InvalidMir(format!("missing local type for `{}`", place.local.0))
            })?;

        for projection in &place.projections {
            match projection {
                Projection::Deref => {
                    let Type::Pointer { pointee, .. } = &current_ty else {
                        return Err(BackendError::InvalidMir(
                            "deref projection requires a pointer-typed place".to_string(),
                        ));
                    };
                    ptr = self
                        .builder
                        .build_load(
                            self.module
                                .lower_basic_type(&current_ty)?
                                .into_pointer_type(),
                            ptr,
                            "deref_ptr",
                        )
                        .map_err(|error| BackendError::Llvm(error.to_string()))?
                        .into_pointer_value();
                    current_ty = pointee.as_ref().clone();
                }
                Projection::Field(index) => {
                    let aggregate_ty = self.module.lower_basic_type(&current_ty)?;
                    let struct_ty = aggregate_ty.into_struct_type();
                    ptr = self
                        .builder
                        .build_struct_gep(struct_ty, ptr, *index, "field_ptr")
                        .map_err(|error| BackendError::Llvm(error.to_string()))?;
                    current_ty = projected_field_type(&current_ty, *index, self.module.mir)?;
                }
            }
        }
        Ok(ptr)
    }

    fn place_type(&self, place: &Place) -> Result<Type, BackendError> {
        let mut current_ty = self
            .function
            .locals
            .get(place.local.0 as usize)
            .map(|local| local.ty.clone())
            .ok_or_else(|| {
                BackendError::InvalidMir(format!("missing local type for `{}`", place.local.0))
            })?;
        for projection in &place.projections {
            match projection {
                Projection::Deref => match current_ty {
                    Type::Pointer { pointee, .. } => current_ty = pointee.as_ref().clone(),
                    _ => {
                        return Err(BackendError::InvalidMir(
                            "deref projection requires a pointer-typed place".to_string(),
                        ));
                    }
                },
                Projection::Field(index) => {
                    current_ty = projected_field_type(&current_ty, *index, self.module.mir)?;
                }
            }
        }
        Ok(current_ty)
    }

    fn block(&self, id: BasicBlockId) -> Result<BasicBlock<'ctx>, BackendError> {
        self.blocks.get(id.0 as usize).copied().ok_or_else(|| {
            BackendError::InvalidMir(format!("missing LLVM basic block for MIR block `{}`", id.0))
        })
    }

    fn context(&self) -> &'ctx Context {
        self.module.context
    }
}

fn op_name(op: BinaryOp) -> &'static str {
    match op {
        BinaryOp::Add => "+",
        BinaryOp::Sub => "-",
        BinaryOp::Mul => "*",
        BinaryOp::Div => "/",
        BinaryOp::Rem => "%",
        BinaryOp::AddWrap => "+%",
        BinaryOp::SubWrap => "-%",
        BinaryOp::MulWrap => "*%",
        BinaryOp::BitAnd => "bAnd",
        BinaryOp::BitOr => "bOr",
        BinaryOp::BitXor => "bXor",
        BinaryOp::BitShl => "bShl",
        BinaryOp::BitShr => "bShr",
    }
}

fn display_type(ty: &Type) -> &'static str {
    match ty {
        Type::Type => "type",
        Type::Bool => "bool",
        Type::I8 => "i8",
        Type::I16 => "i16",
        Type::I32 => "i32",
        Type::I64 => "i64",
        Type::U8 => "u8",
        Type::U16 => "u16",
        Type::U32 => "u32",
        Type::U64 => "u64",
        Type::Isize => "isize",
        Type::Usize => "usize",
        Type::F32 => "f32",
        Type::F64 => "f64",
        Type::String => "string",
        Type::Slice(_) => "slice",
        Type::Pointer { .. } => "pointer",
        Type::Struct(_) => "struct",
        Type::Module(_) => "module",
        Type::ConstInt => "untyped int",
        Type::Unit => "unit",
        Type::Unknown => "_",
    }
}

fn projected_field_type(ty: &Type, index: u32, mir: &MirModule) -> Result<Type, BackendError> {
    match ty {
        Type::Struct(name) => {
            let shape = mir.structs.get(name).ok_or_else(|| {
                BackendError::InvalidMir(format!("missing MIR struct shape for `{name}`"))
            })?;
            shape
                .field_types
                .get(index as usize)
                .cloned()
                .ok_or_else(|| {
                    BackendError::InvalidMir(format!(
                        "field index {} out of bounds for `{name}`",
                        index
                    ))
                })
        }
        Type::Slice(element) => match index {
            0 => Ok(Type::U64),
            1 => Ok(Type::Pointer {
                pointee: element.clone(),
                mutable: false,
            }),
            other => Err(BackendError::InvalidMir(format!(
                "slice field index {other} out of bounds"
            ))),
        },
        Type::String => match index {
            0 => Ok(Type::U64),
            1 => Ok(Type::Pointer {
                pointee: Arc::new(Type::U8),
                mutable: false,
            }),
            other => Err(BackendError::InvalidMir(format!(
                "string field index {other} out of bounds"
            ))),
        },
        other => Err(BackendError::Unsupported(format!(
            "field projection on `{}` is not implemented for LLVM",
            display_type(other)
        ))),
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use ysa_mir::{
        BasicBlock, BasicBlockId, Constant, Local, LocalId, MirFunction, MirModule, MirStruct,
        Operand, Place, Projection, Rvalue, SourceInfo, Statement, Terminator,
    };
    use ysa_sema::{BinaryOp, Type};

    use super::{
        CodegenOptions, ExecutionPlan, LlvmCodeModel, LlvmRelocationModel, Target, emit_llvm_ir,
        emit_object,
    };

    #[test]
    fn linux_targets_map_to_expected_llvm_triples() {
        assert_eq!(
            Target::LINUX_X86_64.llvm_triple(),
            "x86_64-unknown-linux-gnu"
        );
        assert_eq!(
            Target::LINUX_AARCH64.llvm_triple(),
            "aarch64-unknown-linux-gnu"
        );
    }

    #[test]
    fn linux_targets_use_64_bit_pointers() {
        assert_eq!(Target::LINUX_X86_64.pointer_size(), 8);
        assert_eq!(Target::LINUX_AARCH64.pointer_size(), 8);
    }

    #[test]
    fn arm64_execution_uses_qemu() {
        let plan = ExecutionPlan::for_binary(Target::LINUX_AARCH64, "demo");
        assert_eq!(plan.program, "qemu-aarch64");
        assert_eq!(plan.args, vec!["demo".to_string()]);
    }

    #[test]
    fn host_x86_64_execution_runs_binary_directly() {
        let plan = ExecutionPlan::for_binary(Target::LINUX_X86_64, "demo");
        assert_eq!(plan.program, "demo");
        assert!(plan.args.is_empty());
    }

    #[test]
    fn default_codegen_options_target_linux_x86_64() {
        let options = CodegenOptions::default();
        assert_eq!(options.target, Target::LINUX_X86_64);
        assert!(!options.emit_ir);
        assert!(!options.optimize);
        assert_eq!(options.llvm.cpu, "generic");
        assert!(options.llvm.features.is_empty());
        assert_eq!(options.llvm.reloc_model, LlvmRelocationModel::Default);
        assert_eq!(options.llvm.code_model, LlvmCodeModel::Default);
    }

    #[test]
    fn emits_llvm_ir_for_direct_call_and_checked_add() {
        let module = demo_module();
        let ir = emit_llvm_ir(&module, &CodegenOptions::default()).unwrap();
        assert!(ir.contains("target triple = \"x86_64-unknown-linux-gnu\""));
        assert!(ir.contains("define i32 @\"demo.ysa::add_one\"(i32"));
        assert!(ir.contains("define i32 @\"demo.ysa::main\"()"));
        assert!(ir.contains("call { i32, i1 } @llvm.sadd.with.overflow.i32"));
        assert!(ir.contains("call i32 @\"demo.ysa::add_one\""));
    }

    #[test]
    fn emits_llvm_ir_for_switch_control_flow() {
        let module = switch_module();
        let ir = emit_llvm_ir(&module, &CodegenOptions::default()).unwrap();
        assert!(ir.contains("switch i1"));
    }

    #[test]
    fn emits_llvm_ir_for_string_match_control_flow() {
        let module = string_match_module();
        let ir = emit_llvm_ir(&module, &CodegenOptions::default()).unwrap();
        assert!(ir.contains("call i32 @memcmp"));
        assert!(ir.contains("str_match_check_0"));
    }


    #[test]
    fn emits_object_for_x86_64() {
        let module = demo_module();
        let object = emit_object(&module, &CodegenOptions::default()).unwrap();
        assert!(!object.is_empty());
    }

    #[test]
    fn emits_object_for_aarch64() {
        let module = demo_module();
        let options = CodegenOptions {
            target: Target::LINUX_AARCH64,
            ..CodegenOptions::default()
        };
        let object = emit_object(&module, &options).unwrap();
        assert!(!object.is_empty());
    }

    fn demo_module() -> MirModule {
        MirModule {
            source_path: Some("demo.ysa".to_string()),
            structs: HashMap::new(),
            functions: vec![
                MirFunction {
                    name: "add_one".to_string(),
                    canonical_name: "demo.ysa::add_one".to_string(),
                    param_count: 1,
                    locals: vec![
                        Local {
                            name: "value".to_string(),
                            ty: Type::I32,
                            mutable: false,
                        },
                        Local {
                            name: "result".to_string(),
                            ty: Type::I32,
                            mutable: false,
                        },
                    ],
                    blocks: vec![BasicBlock {
                        id: BasicBlockId(0),
                        statements: vec![Statement::Assign {
                            source: SourceInfo {
                                span: ysa_diagnostics::Span::new(0, 0),
                            },
                            target: Place {
                                local: LocalId(1),
                                projections: vec![],
                            },
                            value: Rvalue::Binary {
                                source: SourceInfo {
                                    span: ysa_diagnostics::Span::new(0, 0),
                                },
                                ty: Type::I32,
                                lhs: Operand::Copy(Place {
                                    local: LocalId(0),
                                    projections: vec![],
                                }),
                                op: BinaryOp::Add,
                                rhs: Operand::Const(Constant::Int(1)),
                            },
                        }],
                        terminator: Terminator::Return {
                            source: None,
                            value: Some(Operand::Copy(Place {
                                local: LocalId(1),
                                projections: vec![],
                            })),
                        },
                    }],
                    return_type: Type::I32,
                },
                MirFunction {
                    name: "main".to_string(),
                    canonical_name: "demo.ysa::main".to_string(),
                    param_count: 0,
                    locals: vec![Local {
                        name: "result".to_string(),
                        ty: Type::I32,
                        mutable: false,
                    }],
                    blocks: vec![BasicBlock {
                        id: BasicBlockId(0),
                        statements: vec![Statement::Assign {
                            source: SourceInfo {
                                span: ysa_diagnostics::Span::new(0, 0),
                            },
                            target: Place {
                                local: LocalId(0),
                                projections: vec![],
                            },
                            value: Rvalue::Call {
                                source: SourceInfo {
                                    span: ysa_diagnostics::Span::new(0, 0),
                                },
                                ty: Type::I32,
                                callee: "demo.ysa::add_one".to_string(),
                                args: vec![Operand::Const(Constant::Int(41))],
                            },
                        }],
                        terminator: Terminator::Return {
                            source: None,
                            value: Some(Operand::Copy(Place {
                                local: LocalId(0),
                                projections: vec![],
                            })),
                        },
                    }],
                    return_type: Type::I32,
                },
            ],
        }
    }

    fn string_match_module() -> MirModule {
        MirModule {
            source_path: Some("demo.ysa".to_string()),
            structs: HashMap::new(),
            functions: vec![MirFunction {
                name: "main".to_string(),
                canonical_name: "demo.ysa::main".to_string(),
                param_count: 0,
                locals: vec![Local {
                    name: "value".to_string(),
                    ty: Type::String,
                    mutable: false,
                }],
                blocks: vec![
                    BasicBlock {
                        id: BasicBlockId(0),
                        statements: vec![Statement::Assign {
                            source: SourceInfo {
                                span: ysa_diagnostics::Span::new(0, 0),
                            },
                            target: Place {
                                local: LocalId(0),
                                projections: vec![],
                            },
                            value: Rvalue::Use {
                                source: SourceInfo {
                                    span: ysa_diagnostics::Span::new(0, 0),
                                },
                                ty: Type::String,
                                operand: Operand::Const(Constant::String("yes".to_string())),
                            },
                        }],
                        terminator: Terminator::Switch {
                            source: SourceInfo {
                                span: ysa_diagnostics::Span::new(0, 0),
                            },
                            discr: Operand::Copy(Place {
                                local: LocalId(0),
                                projections: vec![],
                            }),
                            arms: vec![(Constant::String("yes".to_string()), BasicBlockId(1))],
                            otherwise: Some(BasicBlockId(2)),
                        },
                    },
                    BasicBlock {
                        id: BasicBlockId(1),
                        statements: vec![],
                        terminator: Terminator::Return {
                            source: None,
                            value: Some(Operand::Const(Constant::Int(1))),
                        },
                    },
                    BasicBlock {
                        id: BasicBlockId(2),
                        statements: vec![],
                        terminator: Terminator::Return {
                            source: None,
                            value: Some(Operand::Const(Constant::Int(0))),
                        },
                    },
                ],
                return_type: Type::I32,
            }],
        }
    }

    fn switch_module() -> MirModule {
        MirModule {
            source_path: Some("switch.ysa".to_string()),
            structs: HashMap::new(),
            functions: vec![MirFunction {
                name: "main".to_string(),
                canonical_name: "switch.ysa::main".to_string(),
                param_count: 0,
                locals: vec![Local {
                    name: "flag".to_string(),
                    ty: Type::Bool,
                    mutable: false,
                }],
                blocks: vec![
                    BasicBlock {
                        id: BasicBlockId(0),
                        statements: vec![Statement::Assign {
                            source: SourceInfo {
                                span: ysa_diagnostics::Span::new(0, 0),
                            },
                            target: Place {
                                local: LocalId(0),
                                projections: vec![],
                            },
                            value: Rvalue::Use {
                                source: SourceInfo {
                                    span: ysa_diagnostics::Span::new(0, 0),
                                },
                                ty: Type::Bool,
                                operand: Operand::Const(Constant::Bool(true)),
                            },
                        }],
                        terminator: Terminator::Switch {
                            source: SourceInfo {
                                span: ysa_diagnostics::Span::new(0, 0),
                            },
                            discr: Operand::Copy(Place {
                                local: LocalId(0),
                                projections: vec![],
                            }),
                            arms: vec![(Constant::Bool(true), BasicBlockId(1))],
                            otherwise: Some(BasicBlockId(2)),
                        },
                    },
                    BasicBlock {
                        id: BasicBlockId(1),
                        statements: vec![],
                        terminator: Terminator::Return {
                            source: None,
                            value: Some(Operand::Const(Constant::Int(1))),
                        },
                    },
                    BasicBlock {
                        id: BasicBlockId(2),
                        statements: vec![],
                        terminator: Terminator::Return {
                            source: None,
                            value: Some(Operand::Const(Constant::Int(0))),
                        },
                    },
                ],
                return_type: Type::I64,
            }],
        }
    }

    #[test]
    fn emits_llvm_ir_for_structs() {
        let mut structs = HashMap::new();
        structs.insert(
            "Vec2".to_string(),
            MirStruct {
                field_names: vec!["x".to_string(), "y".to_string()],
                field_types: vec![Type::I32, Type::I32],
            },
        );
        let module = MirModule {
            source_path: Some("vec2.ysa".to_string()),
            structs,
            functions: vec![MirFunction {
                name: "main".to_string(),
                canonical_name: "vec2.ysa::main".to_string(),
                param_count: 0,
                locals: vec![
                    Local {
                        name: "point".to_string(),
                        ty: Type::Struct("Vec2".to_string()),
                        mutable: true,
                    },
                    Local {
                        name: "value".to_string(),
                        ty: Type::I32,
                        mutable: false,
                    },
                ],
                blocks: vec![BasicBlock {
                    id: BasicBlockId(0),
                    statements: vec![
                        Statement::Assign {
                            source: SourceInfo {
                                span: ysa_diagnostics::Span::new(0, 0),
                            },
                            target: Place {
                                local: LocalId(0),
                                projections: vec![],
                            },
                            value: Rvalue::AggregateStruct {
                                source: SourceInfo {
                                    span: ysa_diagnostics::Span::new(0, 0),
                                },
                                ty: Type::Struct("Vec2".to_string()),
                                fields: vec![
                                    Operand::Const(Constant::Int(1)),
                                    Operand::Const(Constant::Int(2)),
                                ],
                            },
                        },
                        Statement::Assign {
                            source: SourceInfo {
                                span: ysa_diagnostics::Span::new(0, 0),
                            },
                            target: Place {
                                local: LocalId(1),
                                projections: vec![],
                            },
                            value: Rvalue::Binary {
                                source: SourceInfo {
                                    span: ysa_diagnostics::Span::new(0, 0),
                                },
                                ty: Type::I32,
                                lhs: Operand::Copy(Place {
                                    local: LocalId(0),
                                    projections: vec![Projection::Field(1)],
                                }),
                                op: BinaryOp::Add,
                                rhs: Operand::Const(Constant::Int(1)),
                            },
                        },
                    ],
                    terminator: Terminator::Return {
                        source: None,
                        value: Some(Operand::Copy(Place {
                            local: LocalId(1),
                            projections: vec![],
                        })),
                    },
                }],
                return_type: Type::I32,
            }],
        };
        let ir = emit_llvm_ir(&module, &CodegenOptions::default()).unwrap();
        assert!(ir.contains("%Vec2 = type { i32, i32 }"));
        assert!(ir.contains("getelementptr inbounds"));
    }
}
