use std::sync::Arc;

use ysa_sema::{Expr, ExprKind, MemoryOrder, Type, Value};

use crate::{
    AtomicRmwOp, BasicBlockId, CallTarget, CastKind, Constant, Operand, Rvalue, SourceInfo,
};

use super::{
    MirLowerError,
    constants::contextual_operand_type,
    helpers::builtin_element_type_at,
    state::{FunctionLowerer, LocalIds, proc_ref_constant_from_expr},
};

impl<'a> FunctionLowerer<'a, '_> {
    pub(super) fn lower_call(
        &mut self,
        expr: &'a Expr,
        callee: &'a Expr,
        args: &'a [Expr],
        current: &mut BasicBlockId,
        local_ids: &LocalIds,
    ) -> Result<Rvalue, MirLowerError> {
        use ysa_syntax::BuiltinKind;
        match &callee.kind {
            ExprKind::Builtin(BuiltinKind::TypeTrace) => self.lower_type_trace_call(expr, args),
            ExprKind::Builtin(BuiltinKind::Splat) => {
                self.lower_splat_call(expr, args, current, local_ids)
            }
            ExprKind::Builtin(BuiltinKind::Assert) => {
                self.lower_assertion(expr, args, current, local_ids)
            }
            ExprKind::Builtin(BuiltinKind::WithGc) => Ok(Self::lower_with_gc_call(expr)),
            ExprKind::Builtin(BuiltinKind::CreateGc) => Ok(Self::lower_create_gc_call(expr)),
            ExprKind::Builtin(BuiltinKind::SliceFromPtr) => {
                let ptr = self.call_arg(args, 0, expr, "@sliceFromPtr")?;
                let len = self.call_arg(args, 1, expr, "@sliceFromPtr")?;
                let ptr = self.lower_expr_operand(ptr, current, local_ids)?;
                let len = self.lower_expr_operand(len, current, local_ids)?;
                Ok(Rvalue::SliceFromPtr {
                    source: SourceInfo { span: expr.span },
                    ty: expr.ty.clone(),
                    ptr,
                    len,
                })
            }
            ExprKind::Builtin(
                BuiltinKind::IntCast
                | BuiltinKind::Truncate
                | BuiltinKind::PtrCast
                | BuiltinKind::FloatFromInt
                | BuiltinKind::IntFromFloat
                | BuiltinKind::FloatCast,
            ) => self.lower_cast_call(expr, callee, args, current, local_ids),
            ExprKind::Builtin(BuiltinKind::MemCopy | BuiltinKind::MemCopyN) => {
                self.lower_mem_copy_call(expr, args, current, local_ids)
            }
            ExprKind::Builtin(BuiltinKind::MemSet) => {
                self.lower_mem_set_call(expr, args, current, local_ids)
            }
            ExprKind::Builtin(BuiltinKind::GcSpawn) => {
                self.lower_gc_spawn(expr, args, current, local_ids)
            }
            ExprKind::Builtin(BuiltinKind::GcJoin) => {
                self.lower_gc_join(expr, args, current, local_ids)
            }
            ExprKind::Builtin(BuiltinKind::Null) => self.lower_null_call(expr, args),
            ExprKind::Builtin(BuiltinKind::Closure) => {
                self.lower_runtime_call(expr, callee, args, current, local_ids)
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
            ) => self.lower_atomic_call(expr, kind, args, current, local_ids),
            ExprKind::Builtin(kind @ (BuiltinKind::VolatileLoad | BuiltinKind::VolatileStore)) => {
                self.lower_volatile_call(expr, kind, args, current, local_ids)
            }
            ExprKind::Builtin(
                BuiltinKind::SizeOf | BuiltinKind::AlignOf | BuiltinKind::OffsetOf,
            ) => {
                let Some(constant) = super::constant_from_expr_with_hint(expr, None) else {
                    return Err(self.error(
                        Some(expr.span),
                        "layout builtin did not resolve to a compile-time constant",
                    ));
                };
                Ok(Rvalue::Use {
                    source: SourceInfo { span: expr.span },
                    ty: expr.ty.clone(),
                    operand: Operand::Const(constant),
                })
            }
            ExprKind::Builtin(kind) => Err(self.error(
                Some(expr.span),
                format!(
                    "compile-time-only builtin `@{}` reached MIR lowering",
                    kind.name()
                ),
            )),
            _ => self.lower_runtime_call(expr, callee, args, current, local_ids),
        }
    }

    fn lower_type_trace_call(&self, expr: &Expr, args: &[Expr]) -> Result<Rvalue, MirLowerError> {
        Ok(Rvalue::TypeTrace {
            source: SourceInfo { span: expr.span },
            ty: expr.ty.clone(),
            element_ty: builtin_element_type_at(args, 0, "typeTrace")
                .map_err(|message| self.error(Some(expr.span), message))?,
        })
    }

    fn lower_splat_call(
        &mut self,
        expr: &'a Expr,
        args: &'a [Expr],
        current: &mut BasicBlockId,
        local_ids: &LocalIds,
    ) -> Result<Rvalue, MirLowerError> {
        let value = self.call_arg(args, 1, expr, "@splat")?;
        Ok(Rvalue::ArraySplat {
            source: SourceInfo { span: expr.span },
            ty: expr.ty.clone(),
            value: self.lower_expr_operand(value, current, local_ids)?,
        })
    }

    fn lower_atomic_call(
        &mut self,
        expr: &'a Expr,
        kind: &ysa_syntax::BuiltinKind,
        args: &'a [Expr],
        current: &mut BasicBlockId,
        local_ids: &LocalIds,
    ) -> Result<Rvalue, MirLowerError> {
        let source = SourceInfo { span: expr.span };
        let mut pointer = |this: &mut Self, index| {
            let arg = this.call_arg(args, index, expr, kind.name())?;
            this.lower_expr_operand(arg, current, local_ids)
        };
        match kind {
            ysa_syntax::BuiltinKind::AtomicInit => {
                let value = self.call_arg(args, 1, expr, "@atomicInit")?;
                Ok(Rvalue::AtomicInit {
                    source,
                    ty: expr.ty.clone(),
                    value: self.lower_expr_operand(value, current, local_ids)?,
                })
            }
            ysa_syntax::BuiltinKind::AtomicLoad => Ok(Rvalue::AtomicLoad {
                source,
                ty: expr.ty.clone(),
                pointer: pointer(self, 0)?,
                order: self.atomic_order_arg(args, 1, expr, kind)?,
            }),
            ysa_syntax::BuiltinKind::AtomicStore => {
                let value = self.call_arg(args, 1, expr, "@atomicStore")?;
                Ok(Rvalue::AtomicStore {
                    source,
                    ty: self.atomic_inner_from_pointer_arg(args, expr, kind)?,
                    pointer: pointer(self, 0)?,
                    value: self.lower_expr_operand(value, current, local_ids)?,
                    order: self.atomic_order_arg(args, 2, expr, kind)?,
                })
            }
            ysa_syntax::BuiltinKind::AtomicCompareExchange => {
                let expected = self.call_arg(args, 1, expr, "@atomicCompareExchange")?;
                let desired = self.call_arg(args, 2, expr, "@atomicCompareExchange")?;
                Ok(Rvalue::AtomicCompareExchange {
                    source,
                    ty: expr.ty.clone(),
                    pointer: pointer(self, 0)?,
                    expected: self.lower_expr_operand(expected, current, local_ids)?,
                    desired: self.lower_expr_operand(desired, current, local_ids)?,
                    success: self.atomic_order_arg(args, 3, expr, kind)?,
                    failure: self.atomic_order_arg(args, 4, expr, kind)?,
                })
            }
            ysa_syntax::BuiltinKind::AtomicExchange
            | ysa_syntax::BuiltinKind::AtomicFetchAdd
            | ysa_syntax::BuiltinKind::AtomicFetchSub
            | ysa_syntax::BuiltinKind::AtomicFetchAnd
            | ysa_syntax::BuiltinKind::AtomicFetchOr
            | ysa_syntax::BuiltinKind::AtomicFetchXor => {
                let value = self.call_arg(args, 1, expr, kind.name())?;
                Ok(Rvalue::AtomicRmw {
                    source,
                    ty: expr.ty.clone(),
                    pointer: pointer(self, 0)?,
                    op: atomic_rmw_op(kind).ok_or_else(|| {
                        self.error(Some(expr.span), "atomic RMW builtin has no MIR operation")
                    })?,
                    value: self.lower_expr_operand(value, current, local_ids)?,
                    order: self.atomic_order_arg(args, 2, expr, kind)?,
                })
            }
            _ => Err(self.error(
                Some(expr.span),
                "non-atomic builtin reached atomic lowering",
            )),
        }
    }

    fn atomic_order_arg(
        &self,
        args: &[Expr],
        index: usize,
        expr: &Expr,
        kind: &ysa_syntax::BuiltinKind,
    ) -> Result<MemoryOrder, MirLowerError> {
        let arg = args.get(index).ok_or_else(|| {
            self.error(
                Some(expr.span),
                format!(
                    "@{} is missing atomic ordering argument {index}",
                    kind.name()
                ),
            )
        })?;
        match arg.const_value.as_ref() {
            Some(Value::MemoryOrder(order)) => Ok(*order),
            _ => Err(self.error(
                Some(arg.span),
                format!("@{} ordering is not compile-time known", kind.name()),
            )),
        }
    }

    fn lower_volatile_call(
        &mut self,
        expr: &'a Expr,
        kind: &ysa_syntax::BuiltinKind,
        args: &'a [Expr],
        current: &mut BasicBlockId,
        local_ids: &LocalIds,
    ) -> Result<Rvalue, MirLowerError> {
        let source = SourceInfo { span: expr.span };
        let pointer = {
            let arg = self.call_arg(args, 0, expr, kind.name())?;
            self.lower_expr_operand(arg, current, local_ids)?
        };
        if matches!(kind, ysa_syntax::BuiltinKind::VolatileLoad) {
            return Ok(Rvalue::VolatileLoad {
                source,
                ty: expr.ty.clone(),
                pointer,
            });
        }
        let value = self.call_arg(args, 1, expr, "@volatileStore")?;
        Ok(Rvalue::VolatileStore {
            source,
            ty: self.volatile_pointee_from_pointer_arg(args, expr, kind)?,
            pointer,
            value: self.lower_expr_operand(value, current, local_ids)?,
        })
    }

    fn volatile_pointee_from_pointer_arg(
        &self,
        args: &[Expr],
        expr: &Expr,
        kind: &ysa_syntax::BuiltinKind,
    ) -> Result<Type, MirLowerError> {
        let Some(Type::Pointer { pointee, .. }) = args.first().map(|arg| &arg.ty) else {
            return Err(self.error(
                Some(expr.span),
                format!("@{} is missing its typed pointer", kind.name()),
            ));
        };
        Ok(pointee.as_ref().clone())
    }

    fn atomic_inner_from_pointer_arg(
        &self,
        args: &[Expr],
        expr: &Expr,
        kind: &ysa_syntax::BuiltinKind,
    ) -> Result<Type, MirLowerError> {
        let Some(Type::Pointer { pointee, .. }) = args.first().map(|arg| &arg.ty) else {
            return Err(self.error(
                Some(expr.span),
                format!("@{} is missing its typed atomic pointer", kind.name()),
            ));
        };
        let Type::Atomic(inner) = pointee.as_ref() else {
            return Err(self.error(
                Some(expr.span),
                format!("@{} pointer does not reference atomic storage", kind.name()),
            ));
        };
        Ok(inner.as_ref().clone())
    }

    fn lower_with_gc_call(expr: &'a Expr) -> Rvalue {
        Rvalue::GcEnable {
            source: SourceInfo { span: expr.span },
        }
    }

    fn lower_create_gc_call(expr: &'a Expr) -> Rvalue {
        Rvalue::InitGc {
            source: SourceInfo { span: expr.span },
            ty: expr.ty.clone(),
        }
    }

    fn lower_cast_call(
        &mut self,
        expr: &'a Expr,
        callee: &'a Expr,
        args: &'a [Expr],
        current: &mut BasicBlockId,
        local_ids: &LocalIds,
    ) -> Result<Rvalue, MirLowerError> {
        let kind = match &callee.kind {
            ExprKind::Builtin(ysa_syntax::BuiltinKind::IntCast) => CastKind::Int,
            ExprKind::Builtin(ysa_syntax::BuiltinKind::Truncate) => CastKind::Truncate,
            ExprKind::Builtin(ysa_syntax::BuiltinKind::PtrCast) => CastKind::Ptr,
            ExprKind::Builtin(ysa_syntax::BuiltinKind::FloatFromInt) => CastKind::FloatFromInt,
            ExprKind::Builtin(ysa_syntax::BuiltinKind::IntFromFloat) => CastKind::IntFromFloat,
            ExprKind::Builtin(ysa_syntax::BuiltinKind::FloatCast) => CastKind::Float,
            _ => {
                return Err(self.error(Some(callee.span), "non-cast builtin reached cast lowering"));
            }
        };
        let value = self.call_arg(args, 1, expr, "cast")?;
        // An untyped float source converts with `f64` precision.
        let source_ty = contextual_operand_type(value, Some(&Type::F64));
        Ok(Rvalue::Cast {
            source: SourceInfo { span: expr.span },
            kind,
            ty: expr.ty.clone(),
            value: self.lower_expr_operand_as(value, Some(&source_ty), current, local_ids)?,
            source_ty,
        })
    }

    fn lower_mem_copy_call(
        &mut self,
        expr: &'a Expr,
        args: &'a [Expr],
        current: &mut BasicBlockId,
        local_ids: &LocalIds,
    ) -> Result<Rvalue, MirLowerError> {
        let dst = self.call_arg(args, 0, expr, "@memCopy")?;
        let src = self.call_arg(args, 1, expr, "@memCopy")?;
        Ok(Rvalue::MemCopy {
            source: SourceInfo { span: expr.span },
            dst: self.lower_expr_operand(dst, current, local_ids)?,
            src: self.lower_expr_operand(src, current, local_ids)?,
            count: args
                .get(2)
                .map(|count| self.lower_expr_operand(count, current, local_ids))
                .transpose()?,
        })
    }

    fn lower_mem_set_call(
        &mut self,
        expr: &'a Expr,
        args: &'a [Expr],
        current: &mut BasicBlockId,
        local_ids: &LocalIds,
    ) -> Result<Rvalue, MirLowerError> {
        let dst = self.call_arg(args, 0, expr, "@memSet")?;
        let value = self.call_arg(args, 1, expr, "@memSet")?;
        let value_ty = match &dst.ty {
            Type::Slice { element, .. } => Some(element.as_ref()),
            _ => None,
        };
        Ok(Rvalue::MemSet {
            source: SourceInfo { span: expr.span },
            dst: self.lower_expr_operand(dst, current, local_ids)?,
            value: self.lower_value_operand_as(value, value_ty, current, local_ids)?,
        })
    }

    fn lower_null_call(&self, expr: &'a Expr, args: &'a [Expr]) -> Result<Rvalue, MirLowerError> {
        let Some(ysa_sema::Value::Type(target_ty)) =
            args.first().and_then(|arg| arg.const_value.as_ref())
        else {
            return Err(self.error(
                Some(expr.span),
                "@null requires a compile-time type argument",
            ));
        };
        Ok(Rvalue::Use {
            source: SourceInfo { span: expr.span },
            ty: target_ty.clone(),
            operand: Operand::Const(Constant::Null(target_ty.clone())),
        })
    }

    fn lower_runtime_call(
        &mut self,
        expr: &'a Expr,
        callee: &'a Expr,
        args: &'a [Expr],
        current: &mut BasicBlockId,
        local_ids: &LocalIds,
    ) -> Result<Rvalue, MirLowerError> {
        if let ExprKind::ProtocolMethod {
            object: base,
            method_index,
            ..
        } = &callee.kind
            && matches!(base.ty, Type::DynamicProtocol(_))
        {
            return self.lower_protocol_call(expr, base, *method_index, args, current, local_ids);
        }
        if matches!(
            callee.kind,
            ExprKind::Builtin(ysa_syntax::BuiltinKind::Closure)
        ) {
            let [code, environment] = args else {
                return Err(self.error(
                    Some(expr.span),
                    "validated @closure call does not have two arguments",
                ));
            };
            let Some(Constant::ProcRef { function, .. }) =
                proc_ref_constant_from_expr(code, self.function_ids)
            else {
                return Err(self.error(
                    Some(code.span),
                    "validated @closure code does not resolve to a function identity",
                ));
            };
            return Ok(Rvalue::Closure {
                source: SourceInfo { span: expr.span },
                ty: expr.ty.clone(),
                function,
                environment: self.lower_expr_operand(environment, current, local_ids)?,
            });
        }
        let Some((callee_target, safepoint)) = self.direct_call_target(expr, callee)? else {
            return self.lower_indirect_call(expr, callee, args, current, local_ids);
        };
        let params = match &callee_target {
            CallTarget::Function(function) => Arc::clone(
                self.runtime_proc_param_types
                    .get(function.0 as usize)
                    .ok_or_else(|| {
                        self.error(Some(expr.span), "missing direct call parameter types")
                    })?,
            ),
            CallTarget::Extern { .. } => {
                let Type::Proc { params, .. } = &callee.ty else {
                    return Err(self.error(Some(callee.span), "external callee is not a procedure"));
                };
                params
                    .iter()
                    .filter(|param| param.ty != Type::Type)
                    .map(|param| param.ty.clone())
                    .collect::<Vec<_>>()
                    .into()
            }
        };
        let args =
            self.lower_direct_call_args(expr, callee, args, &callee_target, current, local_ids)?;
        Ok(Rvalue::Call {
            source: SourceInfo { span: expr.span },
            ty: expr.ty.clone(),
            callee: callee_target,
            abi: Self::call_abi(callee),
            safepoint,
            args: Box::new(args),
            params,
        })
    }

    fn lower_protocol_call(
        &mut self,
        expr: &'a Expr,
        object: &'a Expr,
        method_index: u32,
        args: &'a [Expr],
        current: &mut BasicBlockId,
        local_ids: &LocalIds,
    ) -> Result<Rvalue, MirLowerError> {
        let callee_ty = match &expr.kind {
            ExprKind::Call(callee, _) => &callee.ty,
            _ => &Type::Unknown,
        };
        let Type::Proc { params, .. } = callee_ty else {
            return Err(self.error(
                Some(expr.span),
                "dynamic protocol callee is not a procedure",
            ));
        };
        if args.len() != params.len() {
            return Err(self.error(
                Some(expr.span),
                format!(
                    "protocol call has {} arguments for {} parameters",
                    args.len(),
                    params.len()
                ),
            ));
        }
        let object = self.lower_expr_operand(object, current, local_ids)?;
        let lowered_args = args
            .iter()
            .zip(params.iter())
            .map(|(arg, param)| {
                self.lower_expr_operand_as(arg, Some(&param.ty), current, local_ids)
            })
            .collect::<Result<crate::CallOperands, MirLowerError>>()?;
        Ok(Rvalue::ProtocolCall {
            source: SourceInfo { span: expr.span },
            ty: expr.ty.clone(),
            object,
            method_index,
            params: Arc::clone(params),
            args: Box::new(lowered_args),
        })
    }

    fn direct_call_target(
        &self,
        expr: &Expr,
        callee: &Expr,
    ) -> Result<Option<(CallTarget, bool)>, MirLowerError> {
        if let Some(ysa_sema::Value::ExternProc {
            symbol, contract, ..
        }) = callee.const_value.as_ref()
        {
            return Ok(Some((
                CallTarget::Extern {
                    symbol: symbol.clone(),
                    contract: *contract,
                },
                false,
            )));
        }
        // A call resolved to a generic instantiation names it on the call
        // itself. Otherwise the callee's procedure value names the procedure,
        // which also sees through an alias such as `again :: local`.
        let resolved = expr
            .resolved_to
            .as_deref()
            .filter(|resolved| resolved.decl_id.is_some());
        let function = match (resolved, callee.const_value.as_ref()) {
            (Some(resolved), _) => self.function_ids.get_resolved(resolved),
            (
                None,
                Some(ysa_sema::Value::ProcRef {
                    canonical_path,
                    module_id,
                    decl_id,
                    ..
                }),
            ) => self.function_ids.get_proc(
                *module_id,
                *decl_id,
                canonical_path.instantiation.as_ref(),
            ),
            (None, _) => return Ok(None),
        };
        let function = function.ok_or_else(|| {
            self.error(
                Some(callee.span),
                format!(
                    "callee `{}` has no lowered function identity",
                    callee_name(callee)
                ),
            )
        })?;
        let safepoint = self
            .gc_enabled_procs
            .get(function.0 as usize)
            .copied()
            .ok_or_else(|| {
                self.error(
                    Some(callee.span),
                    "callee GC classification is missing for its function identity",
                )
            })?;
        Ok(Some((CallTarget::Function(function), safepoint)))
    }

    fn lower_indirect_call(
        &mut self,
        expr: &'a Expr,
        callee: &'a Expr,
        args: &'a [Expr],
        current: &mut BasicBlockId,
        local_ids: &LocalIds,
    ) -> Result<Rvalue, MirLowerError> {
        let Type::Proc {
            params,
            return_type,
        } = &callee.ty
        else {
            return Err(self.error(
                Some(callee.span),
                format!(
                    "call callee has no function identity and non-procedure type `{}`",
                    callee.ty.display()
                ),
            ));
        };
        if args.len() != params.len() {
            return Err(self.error(
                Some(expr.span),
                format!(
                    "indirect call has {} arguments for {} parameters",
                    args.len(),
                    params.len()
                ),
            ));
        }
        let args = args
            .iter()
            .zip(params.iter())
            .map(|(arg, param)| {
                self.lower_expr_operand_as(arg, Some(&param.ty), current, local_ids)
            })
            .collect::<Result<_, MirLowerError>>()?;
        Ok(Rvalue::CallPtr {
            source: SourceInfo { span: expr.span },
            ty: expr.ty.clone(),
            callee: self.lower_expr_operand(callee, current, local_ids)?,
            params: Arc::clone(params),
            return_type: return_type.as_ref().clone(),
            args: Box::new(args),
        })
    }

    fn lower_direct_call_args(
        &mut self,
        expr: &'a Expr,
        callee: &'a Expr,
        args: &'a [Expr],
        target: &CallTarget,
        current: &mut BasicBlockId,
        local_ids: &LocalIds,
    ) -> Result<crate::CallOperands, MirLowerError> {
        let lowered = if let CallTarget::Function(function) = target {
            let param_types = self
                .runtime_proc_param_types
                .get(function.0 as usize)
                .ok_or_else(|| {
                    self.error(
                        Some(callee.span),
                        "callee parameter types are missing for its function identity",
                    )
                })?;
            let runtime_args = args.iter().filter(|arg| arg.ty != Type::Type);
            if runtime_args.clone().count() != param_types.len() {
                return Err(self.error(
                    Some(expr.span),
                    format!(
                        "direct call has {} runtime arguments, but its callee expects {}",
                        runtime_args.count(),
                        param_types.len()
                    ),
                ));
            }
            args.iter()
                .filter(|arg| arg.ty != Type::Type)
                .zip(param_types.iter())
                .map(|(arg, param_ty)| {
                    self.lower_expr_operand_as(arg, Some(param_ty), current, local_ids)
                })
                .collect::<Result<_, MirLowerError>>()?
        } else {
            match &callee.ty {
                Type::Proc { params, .. } => {
                    if args.len() != params.len() {
                        return Err(self.error(
                            Some(expr.span),
                            format!(
                                "direct call has {} arguments, but its callee expects {}",
                                args.len(),
                                params.len()
                            ),
                        ));
                    }
                    args.iter()
                        .zip(params.iter())
                        .filter(|(_, param)| param.ty != Type::Type)
                        .map(|(arg, param)| {
                            self.lower_expr_operand_as(arg, Some(&param.ty), current, local_ids)
                        })
                        .collect::<Result<_, MirLowerError>>()?
                }
                _ => args
                    .iter()
                    .map(|arg| self.lower_expr_operand(arg, current, local_ids))
                    .collect::<Result<_, MirLowerError>>()?,
            }
        };
        Ok(lowered)
    }

    fn call_arg<'args>(
        &self,
        args: &'args [Expr],
        index: usize,
        call: &Expr,
        operation: &str,
    ) -> Result<&'args Expr, MirLowerError> {
        args.get(index).ok_or_else(|| {
            self.error(
                Some(call.span),
                format!(
                    "{operation} requires argument {}, but it is missing",
                    index + 1
                ),
            )
        })
    }

    fn call_abi(callee: &Expr) -> crate::CallAbi {
        match callee.const_value.as_ref() {
            Some(ysa_sema::Value::ExternProc {
                gc_mode: ysa_sema::ExternGcMode::Safe,
                ..
            }) => crate::CallAbi::NativeC,
            Some(ysa_sema::Value::ExternProc {
                gc_mode: ysa_sema::ExternGcMode::UnsafeBorrow,
                ..
            }) => crate::CallAbi::NativeCUnsafe,
            _ => crate::CallAbi::Ysa,
        }
    }
}

fn atomic_rmw_op(kind: &ysa_syntax::BuiltinKind) -> Option<AtomicRmwOp> {
    match kind {
        ysa_syntax::BuiltinKind::AtomicExchange => Some(AtomicRmwOp::Exchange),
        ysa_syntax::BuiltinKind::AtomicFetchAdd => Some(AtomicRmwOp::Add),
        ysa_syntax::BuiltinKind::AtomicFetchSub => Some(AtomicRmwOp::Sub),
        ysa_syntax::BuiltinKind::AtomicFetchAnd => Some(AtomicRmwOp::And),
        ysa_syntax::BuiltinKind::AtomicFetchOr => Some(AtomicRmwOp::Or),
        ysa_syntax::BuiltinKind::AtomicFetchXor => Some(AtomicRmwOp::Xor),
        _ => None,
    }
}

/// Names a callee for an internal lowering error.
fn callee_name(callee: &Expr) -> &str {
    match (&callee.resolved_to, &callee.kind) {
        (Some(resolved), _) => &resolved.name,
        (None, ysa_sema::ExprKind::Name(name)) => name,
        (None, _) => "<expression>",
    }
}
