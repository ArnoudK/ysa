use super::*;
use ysa_mir::lower_to_mir;
use ysa_sema::analyze;
use ysa_syntax::parse;

fn effects(source: &str) -> (ysa_mir::MirModule, RuntimeEffects) {
    let parsed = parse(source);
    assert!(parsed.diagnostics.is_empty(), "{:?}", parsed.diagnostics);
    let analyzed = analyze(&parsed.module);
    assert!(
        analyzed.diagnostics.is_empty(),
        "{:?}",
        analyzed.diagnostics
    );
    let mir = lower_to_mir(&analyzed.module).unwrap_or_else(|error| panic!("{error}"));
    let effects = analyze_runtime_effects(&mir).unwrap_or_else(|error| panic!("{error}"));
    (mir, effects)
}

fn id(module: &ysa_mir::MirModule, name: &str) -> FunctionId {
    let Some((index, _)) = module
        .functions
        .iter()
        .enumerate()
        .find(|(_, function)| function.name == name)
    else {
        panic!("missing procedure {name}");
    };
    FunctionId(u32::try_from(index).unwrap_or_else(|error| panic!("{error}")))
}

#[test]
fn callable_fields_parameters_and_returns_preserve_individual_targets() {
    let source = r#"
        native :: @extern(.c, "native", proc(value: i32) i32)
        pure :: proc(value: i32) i32 { return value }
        impure :: proc(value: i32) i32 { return native(value) }
        Callbacks :: struct { read: proc(value: i32) i32, change: proc(value: i32) i32 }
        make :: proc() Callbacks { return Callbacks.{read: pure, change: impure} }
        forward :: proc(callback: proc(value: i32) i32) proc(value: i32) i32 { return callback }
        invoke :: proc(callback: proc(value: i32) i32) i32 { return callback(42) }
        main :: proc() i32 {
            callbacks :: make()
            return invoke(forward(callbacks.read))
        }
    "#;
    let (mir, effects) = effects(source);
    assert!(
        !effects.functions[id(&mir, "main").0 as usize]
            .transitive
            .has_unknown_effects()
    );
    let invoke = &effects.functions[id(&mir, "invoke").0 as usize];
    assert_eq!(invoke.calls.len(), 1);
    assert_eq!(invoke.calls[0].callee, id(&mir, "pure"));
    assert_eq!(
        &source[invoke.calls[0].span.start..invoke.calls[0].span.end],
        "callback(42)"
    );
    assert!(
        effects.functions[id(&mir, "impure").0 as usize]
            .transitive
            .contains(RuntimeEffect::ExternalCall)
    );
}

#[test]
fn bound_closures_and_protocol_slots_follow_their_own_method_effects() {
    let (mir, effects) = effects(
        r"
        Access :: protocol {
            read :: proc(self: ^Self) i32
            write :: proc(self: ^mut Self, value: i32) void
        }
        AnyAccess :: @protocol(Access)
        State :: struct {
            value: i32,
            read :: proc(self: ^State) i32 { return self^.value }
            write :: proc(self: ^mut State, value: i32) void { self^.value = value }
        }
        read_environment :: proc(environment: ^State) i32 { return environment^.value }
        bind :: proc(environment: ^State) proc() i32 { return @closure(read_environment, environment) }
        erase :: proc(state: ^mut State) AnyAccess { return @protocol(Access, state) }
        use_read :: proc(access: AnyAccess, callback: proc() i32) i32 { return access.read() + callback() }
        use_write :: proc(access: AnyAccess) void { access.write(4) }
        main :: proc() i32 {
            state : mut State = State.{value: 3}
            access :: erase(^state)
            callback :: bind(^state)
            result :: use_read(access, callback)
            use_write(access)
            return result
        }
    ",
    );
    let read = &effects.functions[id(&mir, "use_read").0 as usize];
    assert!(!read.transitive.has_unknown_effects());
    assert!(!read.transitive.contains(RuntimeEffect::ReferenceWrite));
    assert_eq!(read.calls.len(), 2);
    let write = id(&mir, "use_write");
    let trace = effects
        .trace(write, RuntimeEffect::ReferenceWrite)
        .unwrap_or_else(|| panic!("missing write witness"));
    assert_eq!(trace.calls.len(), 1);
    assert_eq!(
        mir.functions[trace.operation.function.0 as usize].name,
        "write"
    );
    assert!(
        effects.functions[write.0 as usize]
            .recursion_sites
            .is_empty()
    );
}

#[test]
fn branches_and_loops_keep_all_targets_and_indirect_recursion() {
    let (mir, effects) = effects(
        r"
        pure :: proc() void {}
        recursive :: proc() void { choose(false) }
        choose :: proc(flag: bool) void {
            callback : mut proc() void = pure
            while flag { callback = recursive }
            callback()
        }
        main :: proc() void { choose(true) }
    ",
    );
    let choose = id(&mir, "choose");
    let recursive = id(&mir, "recursive");
    let mut component = vec![choose, recursive];
    component.sort_unstable_by_key(|id| id.0);
    assert_eq!(effects.recursive_components, vec![component]);
    assert_eq!(effects.functions[choose.0 as usize].calls.len(), 2);
    assert!(
        !effects.functions[choose.0 as usize]
            .transitive
            .has_unknown_effects()
    );
}

#[test]
fn unknown_inputs_and_aliased_storage_cannot_hide_behind_a_known_target() {
    let (mir, effects) = effects(
        r"
        pure :: proc() void {}
        uncalled :: proc(input: proc() void, flag: bool) void {
            selected : mut proc() void = pure
            match flag { true => { selected = input } false => {} }
            selected()
        }
        aliased :: proc(slot: ^proc() void) void {
            callback :: slot^
            callback()
        }
        main :: proc() void {
            callback :: pure
            aliased(^callback)
        }
    ",
    );
    let uncalled = &effects.functions[id(&mir, "uncalled").0 as usize];
    assert!(uncalled.transitive.contains(RuntimeEffect::IndirectCall));
    assert_eq!(uncalled.calls[0].callee, id(&mir, "pure"));
    assert_eq!(uncalled.recursion_sites.len(), 1);
    assert!(
        effects.functions[id(&mir, "main").0 as usize]
            .transitive
            .contains(RuntimeEffect::IndirectCall)
    );
    assert!(
        !effects.functions[id(&mir, "pure").0 as usize]
            .transitive
            .has_unknown_effects()
    );
}

#[test]
fn address_taken_callable_aggregates_keep_unknown_calls() {
    let (mir, effects) = effects(
        r"
        pure :: proc() void {}
        Holder :: struct { callback: proc() void }
        main :: proc() void {
            holder :: Holder.{callback: pure}
            _ = ^holder
            holder.callback()
        }
    ",
    );
    let main = &effects.functions[id(&mir, "main").0 as usize];
    assert!(main.transitive.contains(RuntimeEffect::IndirectCall));
    assert_eq!(main.calls[0].callee, id(&mir, "pure"));
}

#[test]
fn externally_exposed_callback_parameters_remain_unknown() {
    let (mir, effects) = effects(
        r#"
        pure :: proc() bool { return true }
        invoke :: proc(callback: proc() bool) bool { return callback() }
        native :: @extern(.c, "native", proc(entry: proc(callback: proc() bool) bool) bool, @callbackBorrowed("entry"))
        main :: proc() bool {
            _ = native(invoke)
            return invoke(pure)
        }
    "#,
    );
    let invoke = &effects.functions[id(&mir, "invoke").0 as usize];
    assert!(invoke.transitive.contains(RuntimeEffect::IndirectCall));
    assert_eq!(invoke.calls[0].callee, id(&mir, "pure"));
    assert_eq!(invoke.recursion_sites.len(), 1);
}

#[test]
fn native_recursion_contracts_do_not_hide_callback_cycles() {
    let (mir, effects) = effects(
        r#"
        native :: @extern(.c, "native", proc(entry: proc() void) void, .non_recursive, @callbackBorrowed("entry"))
        callback :: proc() void { native(callback) }
        main :: proc() void { native(callback) }
    "#,
    );
    let callback = id(&mir, "callback");
    assert_eq!(effects.recursive_components, vec![vec![callback]]);
    assert!(
        effects.functions[callback.0 as usize]
            .recursion_sites
            .is_empty()
    );
    assert!(
        effects.functions[callback.0 as usize]
            .transitive
            .contains(RuntimeEffect::ExternalCall)
    );
    assert_eq!(
        effects.functions[id(&mir, "main").0 as usize].calls[0].callee,
        callback
    );
}

#[test]
fn fixed_array_updates_and_nested_indices_keep_all_known_targets() {
    let (mir, effects) = effects(
        r#"
        native :: @extern(.c, "native", proc() void)
        pure :: proc() void {}
        impure :: proc() void { native() }
        Grid :: struct { entries: [2][2]proc() void }
        make :: proc() Grid { return Grid.{entries: [[pure, pure], [pure, pure]]} }
        invoke :: proc(grid: Grid, index: u64) void {
            callback :: grid.entries[1][index]
            callback()
        }
        main :: proc() void {
            grid : mut Grid = make()
            grid.entries[0][1] = impure
            invoke(grid, 0)
        }
    "#,
    );
    let invoke = &effects.functions[id(&mir, "invoke").0 as usize];
    let mut expected = vec![id(&mir, "pure"), id(&mir, "impure")];
    expected.sort_unstable_by_key(|id| id.0);
    assert_eq!(
        invoke
            .calls
            .iter()
            .map(|call| call.callee)
            .collect::<Vec<_>>(),
        expected
    );
    assert!(invoke.transitive.contains(RuntimeEffect::ExternalCall));
    assert!(!invoke.transitive.contains(RuntimeEffect::IndirectCall));
    let trace = effects
        .trace(id(&mir, "main"), RuntimeEffect::ExternalCall)
        .unwrap_or_else(|| panic!("missing native effect witness"));
    assert_eq!(
        mir.functions[trace.operation.function.0 as usize].name,
        "impure"
    );
}

#[test]
fn array_splats_pass_known_targets_through_returns_and_parameters() {
    let (mir, effects) = effects(
        r"
        pure :: proc() bool { return true }
        make :: proc() [131072]proc() bool { return @splat([131072]proc() bool, pure) }
        invoke :: proc(handlers: [131072]proc() bool, index: u64) bool {
            callback :: handlers[index]
            return callback()
        }
        main :: proc() bool { return invoke(make(), 17) }
    ",
    );
    let invoke = &effects.functions[id(&mir, "invoke").0 as usize];
    assert_eq!(invoke.calls.len(), 1);
    assert_eq!(invoke.calls[0].callee, id(&mir, "pure"));
    assert!(
        !effects.functions[id(&mir, "main").0 as usize]
            .transitive
            .has_unknown_effects()
    );
}

#[test]
fn pointer_backed_tables_and_unknown_array_inputs_remain_unresolved() {
    let (mir, effects) = effects(
        r"
        pure :: proc() void {}
        uncalled :: proc(input: [2]proc() void, flag: bool) void {
            selected : mut proc() void = pure
            match flag { true => { selected = input[1] } false => {} }
            selected()
        }
        borrowed :: proc(table: []proc() void) void {
            callback :: table[0]
            callback()
        }
        main :: proc() void {
            table :: [pure, pure]
            view :: @sliceFromPtr(@ptrCast([*]proc() void, ^table[0]), 2)
            borrowed(view)
        }
    ",
    );
    assert!(
        effects.functions[id(&mir, "uncalled").0 as usize]
            .transitive
            .contains(RuntimeEffect::IndirectCall)
    );
    assert!(
        effects.functions[id(&mir, "main").0 as usize]
            .transitive
            .contains(RuntimeEffect::IndirectCall)
    );
}

#[test]
fn optional_callable_exposes_its_callback_parameters() {
    let (mir, effects) = effects(
        r"
        pure :: proc() void {}
        invoke :: proc(callback: proc() void) void { callback() }
        optional :: proc(callback: ?proc(callback: proc() void) void) void {}
        main :: proc() void {
            invoke(pure)
            optional(Some(invoke))
        }
    ",
    );
    assert!(
        effects.functions[id(&mir, "invoke").0 as usize]
            .transitive
            .contains(RuntimeEffect::IndirectCall)
    );
}
