//! Iterative graph algorithms keep compiler stack use independent of program depth.

use super::{EffectCallKind, FunctionEffects};
use std::collections::VecDeque;
use ysa_mir::FunctionId;

pub(super) fn propagate(functions: &mut [FunctionEffects]) {
    let mut callers = vec![Vec::new(); functions.len()];
    for (index, function) in functions.iter().enumerate() {
        for call in &function.calls {
            callers[call.callee.0 as usize].push(index);
        }
    }
    let mut queue: VecDeque<_> = (0..functions.len()).collect();
    let mut queued = vec![true; functions.len()];
    while let Some(callee) = queue.pop_front() {
        queued[callee] = false;
        let effects = functions[callee].transitive;
        for &caller in &callers[callee] {
            if functions[caller].transitive.extend(effects) && !queued[caller] {
                queued[caller] = true;
                queue.push_back(caller);
            }
        }
    }
}

pub(super) fn recursive_components(functions: &[FunctionEffects]) -> Vec<Vec<FunctionId>> {
    let mut reverse = vec![Vec::new(); functions.len()];
    for function in functions {
        for call in &function.calls {
            if call.kind == EffectCallKind::Call {
                reverse[call.callee.0 as usize].push(call.caller);
            }
        }
    }
    let order = finishing_order(functions);
    let mut visited = vec![false; functions.len()];
    let mut components = Vec::new();
    for root in order.into_iter().rev() {
        if visited[root.0 as usize] {
            continue;
        }
        let mut stack = vec![root];
        visited[root.0 as usize] = true;
        let mut component = Vec::new();
        while let Some(function) = stack.pop() {
            component.push(function);
            for &caller in &reverse[function.0 as usize] {
                if !visited[caller.0 as usize] {
                    visited[caller.0 as usize] = true;
                    stack.push(caller);
                }
            }
        }
        let recursive = component.len() > 1
            || functions[root.0 as usize]
                .calls
                .iter()
                .any(|call| call.kind == EffectCallKind::Call && call.callee == root);
        if recursive {
            component.sort_unstable_by_key(|function| function.0);
            components.push(component);
        }
    }
    components.sort_unstable_by_key(|component| component[0].0);
    components
}

fn finishing_order(functions: &[FunctionEffects]) -> Vec<FunctionId> {
    let mut visited = vec![false; functions.len()];
    let mut order = Vec::with_capacity(functions.len());
    for (root, _) in (0..u32::MAX).zip(functions) {
        let index = root as usize;
        if visited[index] {
            continue;
        }
        visited[index] = true;
        let mut stack = vec![(FunctionId(root), 0)];
        while let Some((function, next)) = stack.last_mut() {
            let caller = *function;
            let calls = &functions[caller.0 as usize].calls;
            if let Some(call) = calls.get(*next) {
                *next += 1;
                let target = call.callee.0 as usize;
                if call.kind == EffectCallKind::Call && !visited[target] {
                    visited[target] = true;
                    stack.push((call.callee, 0));
                }
            } else {
                order.push(caller);
                stack.pop();
            }
        }
    }
    order
}
