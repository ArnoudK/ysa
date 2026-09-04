#!/usr/bin/env python3
"""Split sema tests.rs into topic-based sub-files with hardcoded group assignments."""

import os, re

SRC = os.path.join(os.path.dirname(__file__), '..', 'crates', 'ysa-sema', 'src', 'tests.rs')
DST = os.path.join(os.path.dirname(__file__), '..', 'crates', 'ysa-sema', 'src', 'tests')
os.makedirs(DST, exist_ok=True)

with open(SRC) as f:
    text = f.read()
    lines = text.splitlines(keepends=True)

def find_block_end(start_idx):
    brace = 0
    started = False
    j = start_idx
    n = len(lines)
    while j < n:
        for ch in lines[j]:
            if ch == '{': brace += 1; started = True
            elif ch == '}': brace -= 1
        if started and brace == 0:
            return j + 1
        j += 1
    return n

test_entries = []
i = 0
n = len(lines)
while i < n:
    if lines[i].strip() == '#[test]':
        start = i + 1
        fn_line = lines[i + 1] if i + 1 < n else ''
        m = re.search(r'fn (\w+)', fn_line)
        name = m.group(1) if m else 'unknown'
        end = find_block_end(i + 1)
        test_entries.append((start, end, name))
        i = end
        continue
    i += 1

# Group assignments
entries = [
    ("unresolved_aggregate_has_no_stable_identity", "struct_tests"),
    ("marks_mutable_parameters_and_const_values", "struct_tests"),
    ("local_resolved_names_keep_binding_definition_spans", "struct_tests"),
    ("resolves_this_inside_struct_containers_only", "struct_tests"),
    ("resolves_this_inside_module_containers", "struct_tests"),
    ("resolves_container_const_values", "struct_tests"),
    ("collects_protocol_declarations", "struct_tests"),
    ("invalid_container_and_protocol_diagnostics_are_structured", "struct_tests"),
    ("resolves_top_level_this_alias", "struct_tests"),
    ("collects_type_references_to_struct_containers", "struct_tests"),
    ("local_struct_aliases_can_be_reused_in_later_local_type_fields", "struct_tests"),
    ("structs_use_c_style_field_order_and_padding_by_default", "struct_tests"),
    ("nested_structs_and_builtin_views_have_layouts", "struct_tests"),
    ("structs_are_c_abi_compatible_by_default_for_plain_fields", "struct_tests"),
    ("reports_recursive_struct_layouts_as_diagnostics", "struct_tests"),
    ("unsupported_struct_fields_do_not_panic_while_collecting_layouts", "struct_tests"),
    ("allows_recursive_structs_through_pointer_fields", "struct_tests"),
    ("invalid_struct_literal_diagnostics_are_structured", "struct_tests"),
    ("classifies_supported_native_c_aggregate_shapes", "struct_tests"),
    ("allows_mut_pointer_values_for_immutable_pointer_fields", "struct_tests"),
    ("rejects_immutable_pointer_values_for_mut_pointer_fields", "struct_tests"),
    ("extern_builtin_produces_typed_extern_proc_value", "extern_tests"),
    ("extern_builtin_records_explicit_unsafe_gc_borrow", "extern_tests"),
    ("invalid_link_and_import_builtin_diagnostics_are_structured", "extern_tests"),
    ("invalid_typecheck_module_diagnostics_are_structured", "comptime"),
    ("target_and_link_builtins_typecheck_inside_comptime_proc_matches", "comptime"),
    ("comptime_matches_options_recursive_payloads_fields_and_guards", "comptime"),
    ("comptime_type_calls_feed_elaboration_without_hidden_runtime_filtering", "comptime"),
    ("comptime_proc_type_calls_accept_mixed_type_and_value_arguments", "comptime"),
    ("comptime_proc_type_calls_accept_allocator_arguments", "comptime"),
    ("rejects_comptime_top_level_main_proc", "comptime"),
    ("analyzes_proc_body_from_decl_head", "declaration"),
    ("classifies_proc_parameter_modes_explicitly", "declaration"),
    ("resolves_value_receiver_methods_on_structs", "declaration"),
    ("resolves_imported_value_receiver_methods_on_structs", "declaration"),
    ("resolves_relative_imported_value_receiver_methods_on_structs", "declaration"),
    ("resolves_pointer_receiver_methods_on_structs", "declaration"),
    ("rejects_top_level_struct_named_main", "main"),
    ("rejects_multiple_top_level_main_procs", "main"),
    ("allows_field_assignment_through_mutable_struct_root", "binding"),
    ("non_reassignable_bindings_suggest_reassignable_binding_syntax", "binding"),
    ("reassignable_typed_bindings_do_not_allow_field_assignment", "binding"),
    ("reassignable_typed_bindings_allow_root_assignment", "binding"),
    ("rejects_field_assignment_through_immutable_pointer_to_struct", "binding"),
    ("rejects_assignment_to_tag_variant_field_projection", "binding"),
    ("analyzes_for_range_and_slice_bindings", "binding"),
    ("rejects_binding_nullable_value_as_nonnullable_without_match", "binding"),
    ("builds_canonical_paths_for_nested_items_and_instantiations", "resolution"),
    ("resolves_nested_container_members_lexically", "resolution"),
    ("resolves_builtin_imports_to_canonical_module_paths", "resolution"),
    ("coerces_negative_const_ints_without_truncation", "resolution"),
    ("resolves_slice_pointer_and_string_types", "resolution"),
    ("generated_struct_methods_resolve_receiver_and_binding_types", "resolution"),
    ("resolves_allocator_builtins", "allocator"),
    ("resolves_allocator_methods_on_allocator_values", "allocator"),
    ("create_alloc_makes_allocator_handles_explicit", "allocator"),
    ("invalid_core_builtin_diagnostics_are_structured", "allocator"),
    ("invalid_allocator_builtin_diagnostics_are_structured", "allocator"),
    ("rejects_free_when_allocator_value_does_not_match_allocated_value", "allocator"),
    ("accepts_unknown_length_array_types", "allocator"),
    ("accepts_free_for_c_alloc_values", "allocator"),
    ("accepts_realloc_for_c_and_gc_slices", "allocator"),
    ("rejects_realloc_for_arena_slices", "allocator"),
    ("rejects_stack_allocator_in_struct_fields_and_proc_signatures", "allocator"),
    ("rejects_free_for_non_c_alloc_values", "allocator"),
    ("accepts_relative_dot_ysa_imports", "import"),
    ("reports_unknown_named_package_imports", "import"),
    ("typechecks_checked_wrapping_and_bitwise_binary_ops", "operator"),
    ("typechecks_explicit_float_operators", "operator"),
    ("rejects_plain_float_operators", "operator"),
    ("rejects_float_operators_for_integers", "operator"),
    ("invalid_operator_diagnostics_are_structured", "operator"),
    ("analyzes_logical_not_and_rotate_operators", "operator"),
    ("typechecks_explicit_atomic_operations", "operator"),
    ("diagnoses_invalid_atomic_types_and_orderings_at_the_argument", "operator"),
    ("diagnoses_unsupported_atomic_storage_in_declared_types", "operator"),
    ("call_argument_count_diagnostics_are_structured", "operator"),
    ("typecheck_consumes_generated_heads_from_elaboration", "elaboration"),
    ("elaboration_rejects_conflicting_generated_structs", "elaboration"),
    ("elaboration_registers_specialization_as_generated_proc", "elaboration"),
    ("elaboration_reuses_duplicate_specialization_request", "elaboration"),
    ("elaboration_rejects_unsubstituted_specialization_type_args", "elaboration"),
    ("specialization_instantiates_runtime_proc_head", "elaboration"),
    ("proc_body_records_runtime_generic_specialization_uses", "elaboration"),
    ("type_functions_generate_structs_for_type_positions", "elaboration"),
    ("type_functions_can_return_locally_bound_struct_types", "elaboration"),
    ("type_functions_can_chain_nested_type_function_calls", "elaboration"),
    ("analyzes_while_statements_with_bool_conditions", "control_flow"),
    ("invalid_block_control_diagnostics_are_structured", "control_flow"),
    ("explicit_control_flow_rules_are_structured", "control_flow"),
    ("defer_rejects_control_transfer_and_constant_shifts_are_checked", "control_flow"),
    ("invalid_block_value_diagnostics_are_structured", "control_flow"),
    ("analyzes_option_types_and_some_match_bindings", "nullable"),
    ("rejects_dereferencing_nullable_pointers_without_match", "nullable"),
    ("rejects_field_access_on_nullable_values_without_match", "nullable"),
    ("rejects_binding_nullable_value_as_nonnullable_without_match", "nullable"),
    ("rejects_assigning_nullable_value_to_nonnullable_without_match", "nullable"),
    ("rejects_returning_nullable_value_as_nonnullable_without_match", "nullable"),
    ("rejects_passing_nullable_argument_to_nonnullable_param_without_match", "nullable"),
    ("diagnoses_nullable_argument_use_with_match_guidance", "nullable"),
    ("analyzes_tag_constructors_and_match_bindings", "pattern"),
    ("duplicate_match_arm_diagnostics_are_structured", "pattern"),
    ("match_arms_after_wildcard_are_unreachable", "pattern"),
    ("duplicate_literal_match_arms_are_diagnosed", "pattern"),
    ("empty_integer_match_ranges_are_located_errors", "pattern"),
    ("values_covered_by_previous_match_ranges_are_unreachable", "pattern"),
    ("analyzes_recursive_patterns_and_guard_bindings", "pattern"),
    ("match_guards_are_boolean_and_do_not_contribute_to_coverage", "pattern"),
    ("duplicate_recursive_pattern_bindings_are_located_errors", "pattern"),
    ("invalid_match_pattern_diagnostics_are_structured", "pattern"),
    ("invalid_literal_match_pattern_diagnostics_are_structured", "pattern"),
    ("invalid_tag_constructor_diagnostics_are_structured", "pattern"),
    ("analyzes_empty_tag_variant_construction_and_pattern", "pattern"),
    ("analyzes_error_declarations_and_bare_error_values", "error_handling"),
    ("analyzes_error_union_wrapping_and_matching", "error_handling"),
    ("analyzes_try_and_catch_give", "error_handling"),
    ("analyzes_try_against_current_proc_not_sibling_proc_in_same_container", "error_handling"),
    ("rejects_give_outside_catch", "error_handling"),
    ("analyzes_orelse", "error_handling"),
    ("invalid_try_catch_orelse_diagnostics_are_structured", "error_handling"),
    ("diagnoses_error_union_argument_use_with_try_catch_match_guidance", "error_handling"),
    ("diagnoses_unhandled_error_union_binding_with_guidance", "error_handling"),
    ("rejects_mem_copy_when_source_and_destination_are_the_same_slice", "memory"),
    ("rejects_mem_copy_n_when_known_ranges_overlap", "memory"),
    ("invalid_memory_builtin_diagnostics_are_structured", "memory"),
    ("allows_mem_copy_n_when_known_ranges_are_disjoint", "memory"),
    ("slice_index_expressions_use_element_type", "index"),
    ("slice_index_assignment_targets_use_element_type", "index"),
    ("unknown_length_array_index_expressions_use_element_type", "index"),
    ("unknown_length_array_fields_are_not_available", "index"),
    ("ptr_cast_converts_slice_to_unknown_length_array", "index"),
    ("rejects_implicit_slice_to_unknown_length_array", "index"),
    ("mutable_unknown_length_array_views_allow_index_assignment", "index"),
    ("readonly_unknown_length_array_views_reject_index_assignment", "index"),
    ("readonly_unknown_length_array_view_diagnostic_mentions_mut_view", "index"),
    ("fixed_array_literals_and_indexes_use_element_type", "index"),
    ("invalid_index_diagnostics_are_structured", "index"),
    ("mutable_fixed_array_bindings_allow_index_assignment", "index"),
    ("readonly_fixed_array_bindings_reject_index_assignment", "index"),
    ("can_take_address_of_slice_index_places", "index"),
    ("mutable_slice_views_allow_index_assignment", "index"),
    ("readonly_slice_views_reject_index_assignment", "index"),
    ("type_mismatch_guidance_diagnostics_are_structured", "index"),
    ("invalid_expression_diagnostics_are_structured", "index"),
    ("rejects_address_of_non_place_expressions", "index"),
    ("invalid_for_range_diagnostics_are_structured", "index"),
    ("rejects_compile_time_only_expression_statements_in_runtime_procs", "index"),
]
GROUP = dict(entries)
for _, _, name in test_entries:
    if name not in GROUP:
        GROUP[name] = 'misc'

# ── Write helpers.rs manually ──
with open(os.path.join(DST, 'helpers.rs'), 'w') as f:
    # [L1-L7] Original imports as pub use
    f.write('pub use std::sync::{Arc, LazyLock};\n')
    f.write('\n')
    f.write('pub use ysa_diagnostics::{\n')
    f.write('    AssignmentTargetReason, CallableKind, Diagnostic, DiagnosticKind, ForSourceKind,\n')
    f.write('    SliceRangeBound, TypeMismatchGuidance,\n')
    f.write('};\n')
    f.write('pub use ysa_syntax::parse;\n')
    f.write('\n')
    # [L9-L21] super imports as use crate (just use, not pub — crate items visible via use crate::* in tests)
    f.write('use crate::*;\n')
    f.write('\n')
    # [L22] use crate::Binding — redundant with use crate::*, skip
    # [L23] pub use ysa_target::Target
    f.write('pub use ysa_target::Target;\n')
    f.write('\n')
    # [L26-L30] First helper fn (unresolved_aggregate_has_no_stable_identity is a test, lines 26-30, but we skip it since it's already in struct_tests)
    # Actually lines 26-30 are the first test (unnamed, then follow #[test] at line 25).
    # Wait, line 25 is #[test] and lines 26-30 are the first test fn. But the test function was found earlier.
    # So everything from line 31 onward that's NOT in a test is helper code.
    # Let me just reference lines from the original file selectively:

    # ── From original ──
    # trait RequiredTestValue (lines 32-61) — make pub(crate)
    def lines_1idx(s, e):
        """Yield original lines s..e inclusive (1-indexed)"""
        for idx in range(s - 1, e):
            yield lines[idx].replace('super::', 'crate::')

    # line 32: pub(crate) trait ...
    for l in lines_1idx(32, 32):
        f.write('pub(crate) ' + l)
    # lines 33-61: trait methods + impl blocks
    for l in lines_1idx(33, 61):
        f.write(l)
    f.write('\n')

    # static TEST_SOURCE_MODULE_ID (line 63-64) — make pub on first line only
    for l in lines_1idx(63, 63):
        f.write('pub ' + l)
    for l in lines_1idx(64, 64):
        f.write(l)
    f.write('\n')

    # fn standalone_source_module_id (lines 66-68) — make pub
    for l in lines_1idx(66, 66):
        f.write('pub ' + l)
    for l in lines_1idx(67, 68):
        f.write(l)
    f.write('\n')

    # fn aggregate (lines 70-72) — make pub
    for l in lines_1idx(70, 70):
        f.write('pub ' + l)
    for l in lines_1idx(71, 72):
        f.write(l)
    f.write('\n')

    # fn assert_invalid_extern_builtin_diagnostics (lines 307-354) — make pub
    for l in lines_1idx(307, 307):
        f.write('pub ' + l)
    for l in lines_1idx(308, 354):
        f.write(l)
    f.write('\n')

    # fn assert_invalid_link_import_builtin_diagnostics (lines 356-413) — make pub
    for l in lines_1idx(356, 356):
        f.write('pub ' + l)
    for l in lines_1idx(357, 413):
        f.write(l)
    f.write('\n')

    # fn assert_invalid_try_catch_orelse_diagnostics (lines 5044-5101) — make pub
    for l in lines_1idx(5044, 5044):
        f.write('pub ' + l)
    for l in lines_1idx(5045, 5101):
        f.write(l)
    f.write('\n')

    # fn assert_invalid_mem_copy_diagnostics (lines 5237-5289) — make pub
    for l in lines_1idx(5237, 5237):
        f.write('pub ' + l)
    for l in lines_1idx(5238, 5289):
        f.write(l)
    f.write('\n')

    # fn assert_invalid_mem_set_diagnostics (lines 5291-5323) — make pub
    for l in lines_1idx(5291, 5291):
        f.write('pub ' + l)
    for l in lines_1idx(5292, 5323):
        f.write(l)

# ── Topic files ──
grouped = {}
for start, end, name in test_entries:
    g = GROUP[name]
    if g not in grouped:
        grouped[g] = []
    grouped[g].append((start, end))

for gname in sorted(grouped.keys()):
    granges = grouped[gname]
    with open(os.path.join(DST, f'{gname}.rs'), 'w') as f:
        f.write('use crate::*;\nuse super::helpers::*;\n\n')
        for (start, end) in granges:
            for idx in range(start - 1, end):
                f.write(lines[idx].replace('super::', ''))

# ── mod.rs ──
topic_order = ['helpers', 'struct_tests', 'extern_tests', 'comptime', 'declaration',
               'main', 'binding', 'resolution', 'allocator', 'import', 'operator',
               'elaboration', 'control_flow', 'nullable', 'pattern',
               'error_handling', 'memory', 'index', 'misc']
with open(os.path.join(DST, 'mod.rs'), 'w') as f:
    for g in topic_order:
        if g in grouped or g == 'helpers':
            f.write(f'pub(crate) mod {g};\n')

n = sum(len(v) for v in grouped.values())
print(f"Found {n} tests across {len(grouped)} topic files")
