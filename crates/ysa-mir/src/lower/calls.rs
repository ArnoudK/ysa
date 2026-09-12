use std::sync::Arc;

use ysa_sema::{Expr, ExprKind, MemoryOrder, Type, Value};

use crate::{
    AtomicRmwOp, BasicBlockId, CallTarget, CastKind, Constant, Operand, Rvalue, SourceInfo,
};

use super::{
    MirLowerError,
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
            ExprKind::Builtin(BuiltinKind::Assert) => {
                self.lower_assertion(expr, args, current, local_ids)
            }
            ExprKind::Builtin(BuiltinKind::WithGc) => Ok(Self::lower_with_gc_call(expr)),
            ExprKind::Builtin(BuiltinKind::CreateGc) => Ok(Self::lower_create_gc_call(expr)),
            ExprKind::Builtin(BuiltinKind::GcAllocator) => {
                self.lower_gc_allocator_call(expr, args, current, local_ids)
            }
            ExprKind::Builtin(BuiltinKind::CreateAlloc) => {
                self.lower_create_alloc_call(expr, args, current, local_ids)
            }
            ExprKind::Builtin(
                BuiltinKind::IntCast | BuiltinKind::Truncate | BuiltinKind::PtrCast,
            ) => self.lower_cast_call(expr, callee, args, current, local_ids),
            ExprKind::Builtin(BuiltinKind::MemCopy | BuiltinKind::MemCopyN) => {
                self.lower_mem_copy_call(expr, args, current, local_ids)
            }
            ExprKind::Builtin(BuiltinKind::MemSet) => {
                self.lower_mem_set_call(expr, args, current, local_ids)
            }
            ExprKind::Builtin(BuiltinKind::AllocatorCreate) => {
                self.lower_allocator_create_call(expr, args, current, local_ids)
            }
            ExprKind::Builtin(BuiltinKind::AllocatorAlloc) => {
                self.lower_allocator_alloc_call(expr, args, current, local_ids)
            }
            ExprKind::Builtin(BuiltinKind::GcCollect) => {
                self.lower_gc_collect_call(expr, args, current, local_ids)
            }
            ExprKind::Builtin(BuiltinKind::GcSpawn) => {
                self.lower_gc_spawn(expr, args, current, local_ids)
            }
            ExprKind::Builtin(BuiltinKind::GcJoin) => {
                self.lower_gc_join(expr, args, current, local_ids)
            }
            ExprKind::Builtin(BuiltinKind::AllocatorRealloc) => {
                self.lower_allocator_realloc_call(expr, args, current, local_ids)
            }
            ExprKind::Builtin(BuiltinKind::AllocatorFree) => {
                self.lower_allocator_free_call(expr, args, current, local_ids)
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
                let Some(constant) = super::helpers::constant_from_expr_with_hint(expr, None)
                else {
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
        }
    }

    fn lower_gc_allocator_call(
        &mut self,
        expr: &'a Expr,
        args: &'a [Expr],
        current: &mut BasicBlockId,
        local_ids: &LocalIds,
    ) -> Result<Rvalue, MirLowerError> {
        let gc = self.call_arg(args, 0, expr, "@gcAllocator")?;
        Ok(Rvalue::GcAllocator {
            source: SourceInfo { span: expr.span },
            gc: self.lower_expr_operand(gc, current, local_ids)?,
        })
    }

    fn lower_create_alloc_call(
        &mut self,
        expr: &'a Expr,
        args: &'a [Expr],
        current: &mut BasicBlockId,
        local_ids: &LocalIds,
    ) -> Result<Rvalue, MirLowerError> {
        let allocator = self.call_arg(args, 0, expr, "@createAlloc")?;
        Ok(Rvalue::Use {
            source: SourceInfo { span: expr.span },
            ty: expr.ty.clone(),
            operand: self.lower_expr_operand(allocator, current, local_ids)?,
        })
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
            _ => {
                return Err(self.error(Some(callee.span), "non-cast builtin reached cast lowering"));
            }
        };
        let value = self.call_arg(args, 1, expr, "cast")?;
        Ok(Rvalue::Cast {
            source: SourceInfo { span: expr.span },
            kind,
            ty: expr.ty.clone(),
            source_ty: value.ty.clone(),
            value: self.lower_expr_operand(value, current, local_ids)?,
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

    fn lower_allocator_create_call(
        &mut self,
        expr: &'a Expr,
        args: &'a [Expr],
        current: &mut BasicBlockId,
        local_ids: &LocalIds,
    ) -> Result<Rvalue, MirLowerError> {
        let allocator = self.call_arg(args, 0, expr, "allocator.create")?;
        let allocator_value = self.lower_expr_operand(allocator, current, local_ids)?;
        Ok(Rvalue::Alloc {
            source: SourceInfo { span: expr.span },
            allocator_value,
            ty: expr.ty.clone(),
            element_ty: builtin_element_type_at(args, 1, "create")
                .map_err(|message| self.error(Some(expr.span), message))?,
            count: Operand::Const(Constant::Int(1)),
        })
    }

    fn lower_allocator_alloc_call(
        &mut self,
        expr: &'a Expr,
        args: &'a [Expr],
        current: &mut BasicBlockId,
        local_ids: &LocalIds,
    ) -> Result<Rvalue, MirLowerError> {
        let allocator = self.call_arg(args, 0, expr, "allocator.alloc")?;
        let count = self.call_arg(args, 2, expr, "allocator.alloc")?;
        let allocator_value = self.lower_expr_operand(allocator, current, local_ids)?;
        Ok(Rvalue::Alloc {
            source: SourceInfo { span: expr.span },
            allocator_value,
            ty: expr.ty.clone(),
            element_ty: builtin_element_type_at(args, 1, "alloc")
                .map_err(|message| self.error(Some(expr.span), message))?,
            count: self.lower_expr_operand(count, current, local_ids)?,
        })
    }

    fn lower_gc_collect_call(
        &mut self,
        expr: &'a Expr,
        args: &'a [Expr],
        current: &mut BasicBlockId,
        local_ids: &LocalIds,
    ) -> Result<Rvalue, MirLowerError> {
        let gc = self.call_arg(args, 0, expr, "gc.collect")?;
        Ok(Rvalue::Collect {
            source: SourceInfo { span: expr.span },
            gc: self.lower_expr_operand(gc, current, local_ids)?,
        })
    }

    fn lower_allocator_realloc_call(
        &mut self,
        expr: &'a Expr,
        args: &'a [Expr],
        current: &mut BasicBlockId,
        local_ids: &LocalIds,
    ) -> Result<Rvalue, MirLowerError> {
        let allocator = self.call_arg(args, 0, expr, "allocator.realloc")?;
        let value = self.call_arg(args, 1, expr, "allocator.realloc")?;
        let count = self.call_arg(args, 2, expr, "allocator.realloc")?;
        let allocator_value = self.lower_expr_operand(allocator, current, local_ids)?;
        Ok(Rvalue::Realloc {
            source: SourceInfo { span: expr.span },
            allocator_value,
            ty: expr.ty.clone(),
            value: self.lower_expr_operand(value, current, local_ids)?,
            count: self.lower_expr_operand(count, current, local_ids)?,
        })
    }

    fn lower_allocator_free_call(
        &mut self,
        expr: &'a Expr,
        args: &'a [Expr],
        current: &mut BasicBlockId,
        local_ids: &LocalIds,
    ) -> Result<Rvalue, MirLowerError> {
        let allocator = self.call_arg(args, 0, expr, "allocator.free")?;
        let value = self.call_arg(args, 1, expr, "allocator.free")?;
        Ok(Rvalue::Free {
            source: SourceInfo { span: expr.span },
            allocator_value: self.lower_expr_operand(allocator, current, local_ids)?,
            value: self.lower_expr_operand(value, current, local_ids)?,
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
            CallTarget::Function(function) => self
                .runtime_proc_param_types
                .get(function.0 as usize)
                .ok_or_else(|| self.error(Some(expr.span), "missing direct call parameter types"))?
                .iter()
                .map(|ty| (*ty).clone())
                .collect::<Vec<_>>()
                .into(),
            CallTarget::Extern(_) => {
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
            object: self.lower_expr_operand(object, current, local_ids)?,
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
        if let Some(ysa_sema::Value::ExternProc { symbol, .. }) = callee.const_value.as_ref() {
            return Ok(Some((CallTarget::Extern(symbol.clone()), false)));
        }
        let resolved = expr
            .resolved_to
            .as_deref()
            .or(callee.resolved_to.as_deref());
        let Some(resolved) = resolved.filter(|resolved| resolved.decl_id.is_some()) else {
            return Ok(None);
        };
        let function = self.function_ids.get_resolved(resolved).ok_or_else(|| {
            self.error(
                Some(callee.span),
                format!(
                    "resolved callee `{}` has no lowered function identity",
                    resolved.name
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
