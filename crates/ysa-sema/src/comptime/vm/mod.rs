use crate::comptime::{
    ComptimeCall, ComptimeFrame, ComptimeInstantiations, ComptimeModuleEnvs, ComptimeValue,
    ComptimeVm, ComptimeVmResult, Diagnostic, ParamMode, Type, lower_comptime_body,
    lower_comptime_type, type_syntax_from_semantic_type,
};

mod builtins;
mod calls;
mod constants;
mod control;
mod error_control;
mod eval;
mod flow;
mod generated;
mod integer;
mod loops;
mod types;
mod value_context;
mod values;
pub(in crate::comptime) use flow::{VmExit, VmResult};
pub(super) use generated::GeneratedStructLiteral;

impl<'a, 'b> ComptimeVm<'a, 'b> {
    pub(in crate::comptime) fn new(
        module_envs: &'a ComptimeModuleEnvs<'a>,
        registration_module: &crate::ModuleKey,
        seen_instantiations: &'b mut ComptimeInstantiations,
        next_decl_id: &'b mut u32,
        next_container_id: &'b mut u32,
        diagnostics: &'b mut Vec<Diagnostic>,
    ) -> Self {
        Self {
            registration_module: registration_module.clone(),
            remaining_loop_iterations: loops::ITERATION_LIMIT,
            call_depth: 0,
            generated_declaration: false,
            assertion_captures: None,
            assertion_stack: Vec::new(),
            const_stack: Vec::new(),
            module_envs,
            seen_instantiations,
            next_decl_id,
            next_container_id,
            diagnostics,
        }
    }

    pub(in crate::comptime) fn execute_call(
        &mut self,
        call: &ComptimeCall<'a>,
    ) -> Option<ComptimeVmResult> {
        self.assertion_stack.push((
            call.proc_head.canonical_path.mangle(),
            call.caller_module_key.clone(),
            call.call_span,
        ));
        let result = self.execute_proc(call);
        self.assertion_stack.pop();
        result
    }

    // Compiler-invoked entries have no source call site to add to the trace.
    pub(in crate::comptime) fn execute_proc(
        &mut self,
        call: &ComptimeCall<'a>,
    ) -> Option<ComptimeVmResult> {
        if self.call_depth == 32 {
            self.diagnostics.push(
                Diagnostic::compile_error(
                    "compile-time evaluation exceeds 32 active procedure calls",
                    Some(call.call_span),
                )
                .with_source_path(call.caller_module_key.display()),
            );
            return None;
        }
        self.call_depth += 1;
        let captures = self.assertion_captures.take();
        let result = self.execute_proc_uncaptured(call);
        self.assertion_captures = captures;
        self.call_depth -= 1;
        result
    }

    fn execute_proc_uncaptured(&mut self, call: &ComptimeCall<'a>) -> Option<ComptimeVmResult> {
        if call.proc_head.params.len() != call.args.len()
            || !call
                .proc_head
                .params
                .iter()
                .all(|param| param.mode == ParamMode::Comptime)
        {
            return None;
        }

        let body = call
            .lowered_body
            .get_or_init(|| lower_comptime_body(&call.proc_syntax.body))
            .as_deref()?;

        let mut frame = ComptimeFrame {
            proc_head: call.proc_head.clone(),
            scope_module: call.proc_head.canonical_path.module.clone(),
            scope_container_id: call.proc_head.container_id,
            locals: call
                .proc_head
                .params
                .iter()
                .zip(call.args.iter())
                .map(|(param, arg)| (param.binding.name.clone(), arg.clone()))
                .collect(),
            local_type_syntaxes: call
                .proc_head
                .params
                .iter()
                .zip(call.arg_type_syntaxes.iter())
                .filter_map(|(param, ty)| Some((param.binding.name.clone(), ty.clone()?)))
                .collect(),
            give_type: None,
            loop_path: Vec::new(),
            arg_displays: call.arg_displays.clone(),
            call_span: call.call_span,
        };
        let mut effects = Vec::new();
        for (param, syntax) in call.proc_head.params.iter().zip(&call.proc_syntax.params) {
            let name = &param.binding.name;
            let value = frame.locals.get(name)?.clone();
            let ty = type_syntax_from_semantic_type(&param.binding.ty, syntax.name_span)?;
            let ty = self
                .lower_type_in_frame(&lower_comptime_type(&ty)?, &mut frame, &mut effects)
                .ok()?;
            let value = self
                .contextualize_comptime_value(value, &ty, &mut frame, &mut effects)
                .ok()?;
            frame.locals.insert(name.clone(), value);
        }
        let return_type = type_syntax_from_semantic_type(
            &call.proc_head.return_type,
            call.proc_head.source_name.span,
        )?;
        frame.proc_head.return_type = self
            .lower_type_in_frame(
                &lower_comptime_type(&return_type)?,
                &mut frame,
                &mut effects,
            )
            .ok()?;
        let result = self.execute_block(body, &mut frame, &mut effects);

        let value = match result {
            Err(VmExit::Return(value)) => *value,
            Ok(()) if frame.proc_head.return_type == Type::Unit => ComptimeValue::Unit,
            Ok(()) | Err(VmExit::Abort) => return None,
            Err(VmExit::Break { label, span } | VmExit::Continue { label, span }) => {
                self.diagnostics.push(
                    Diagnostic::compile_error(
                        label.map_or_else(
                            || "loop exit requires an enclosing loop".to_owned(),
                            |label| format!("loop exit has no enclosing loop labeled `{label}`"),
                        ),
                        Some(span),
                    )
                    .with_source_path(frame.scope_module.display()),
                );
                return None;
            }
            Err(VmExit::Give(_)) => {
                self.diagnostics.push(
                    Diagnostic::compile_error(
                        "`give` requires an enclosing catch block",
                        Some(frame.call_span),
                    )
                    .with_source_path(frame.scope_module.display()),
                );
                return None;
            }
        };
        Some(ComptimeVmResult { value, effects })
    }
}
