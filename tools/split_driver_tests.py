#!/usr/bin/env python3
"""Split driver tests.rs into topic-based sub-files with hardcoded group assignments."""

import os, re

SRC = os.path.join(os.path.dirname(__file__), '..', 'crates', 'ysa-driver', 'src', 'tests.rs')
DST = os.path.join(os.path.dirname(__file__), '..', 'crates', 'ysa-driver', 'src', 'tests')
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
GROUP = {}
entries = [
    ("host_toolchain_defaults_to_direct_runner", "config_tests"),
    ("host_toolchain_resolves_explicit_runner_types", "config_tests"),
    ("host_toolchain_defaults_target_config_to_host", "config_tests"),
    ("host_toolchain_resolves_explicit_target_config", "config_tests"),
    ("config_resolves_llvm_options_file", "config_tests"),
    ("config_resolves_nested_project_config", "config_tests"),
    ("diagnoses_parse_errors_before_config_build", "config_tests"),
    ("reports_config_parse_error", "config_tests"),
    ("reports_config_option_error", "config_tests"),
    ("reports_config_target_error", "config_tests"),
    ("reports_config_build_error", "config_tests"),
    ("reports_config_llvm_option_error", "config_tests"),
    ("reports_config_toolchain_option_error", "config_tests"),
    ("reports_config_runtime_error", "config_tests"),
    ("reports_config_unknown_input_extension", "config_tests"),
    ("reports_host_toolchain_config_error", "config_tests"),

    ("builds_an_empty_project_config", "project_tests"),
    ("builds_a_project_config_with_explicit_name_and_version", "project_tests"),
    ("builds_a_project_config_with_explicit_author", "project_tests"),
    ("builds_a_project_config_with_explicit_target", "project_tests"),
    ("builds_a_project_config_with_explicit_sources", "project_tests"),
    ("builds_a_project_config_with_build_options", "project_tests"),

    ("builds_a_project_config_with_target_package_config", "package_tests"),
    ("builds_a_project_config_with_package_dependencies", "package_tests"),

    ("resolves_no_link_directives_for_basic_proc", "link_tests"),
    ("resolves_link_directives_for_extern_c_proc", "link_tests"),
    ("resolves_link_directives_for_system_library", "link_tests"),
    ("resolves_link_directives_for_js_module", "link_tests"),
    ("resolves_link_directives_for_framework", "link_tests"),
    ("resolves_link_directives_for_link_set", "link_tests"),
    ("resolves_link_directives_for_static_library", "link_tests"),
    ("resolves_link_directives_for_conditional_link_sets", "link_tests"),
    ("reports_comptime_compile_error_in_target_selected_link_directive", "link_tests"),

    ("builds_and_runs_a_native_host_executable", "e2e_basic"),
    ("builds_and_runs_a_native_host_executable_with_various_return_types", "e2e_basic"),
    ("builds_and_runs_a_native_host_executable_with_typed_variable", "e2e_basic"),
    ("builds_and_runs_a_native_host_executable_with_fixed_array_index_assignment", "e2e_basic"),
    ("builds_and_runs_a_native_host_executable_with_ptr_cast_slice_to_unknown_array", "e2e_basic"),
    ("builds_and_runs_a_native_host_executable_with_explicit_integer_conversions", "e2e_basic"),
    ("builds_and_runs_a_native_host_executable_with_mem_set", "e2e_basic"),
    ("builds_and_runs_a_native_host_executable_with_specialized_generic_proc", "e2e_basic"),
    ("builds_and_runs_a_native_host_executable_with_defer", "e2e_basic"),
    ("builds_and_runs_a_native_host_executable_with_mixed_defer_labels", "e2e_basic"),
    ("builds_and_runs_a_native_host_executable_with_break_and_continue", "e2e_basic"),
    ("builds_and_runs_a_native_host_executable_with_reassignable_nonmut_binding", "e2e_basic"),
    ("builds_and_runs_a_native_host_executable_with_imported_proc_body", "e2e_basic"),
    ("reports_diagnostic_for_field_assignment_through_reassignable_nonmut_binding", "e2e_basic"),
    ("builds_and_runs_a_native_host_executable_with_string_args", "e2e_basic"),

    ("builds_and_runs_imported_std_io_buffer_reader", "std_io"),
    ("builds_and_runs_imported_std_io_buffer_writer", "std_io"),
    ("builds_and_runs_imported_std_io_buffered_reader_adapter", "std_io"),
    ("builds_and_runs_imported_std_io_buffered_writer_adapter", "std_io"),
    ("builds_and_runs_imported_std_io_read_exact", "std_io"),
    ("builds_and_runs_imported_std_io_write_exact", "std_io"),
    ("builds_and_runs_imported_std_io_flush_protocol", "std_io"),
    ("builds_and_runs_imported_std_io_copy", "std_io"),
    ("builds_and_runs_imported_std_io_discard", "std_io"),
    ("builds_and_runs_imported_std_io_read_all_alloc", "std_io"),
    ("builds_and_runs_imported_std_io_limit_helpers", "std_io"),
    ("builds_and_runs_imported_std_io_time_now_and_sleep", "std_io"),

    ("builds_and_runs_imported_std_io_helper_cancellation", "std_future"),
    ("builds_and_runs_imported_std_io_sync_future_and_group_tasks", "std_future"),
    ("builds_and_runs_imported_std_io_typed_future_value_storage", "std_future"),
    ("builds_and_runs_imported_std_io_sync_typed_future_task", "std_future"),
    ("builds_and_runs_imported_std_io_sync_typed_future_task_errors", "std_future"),
    ("builds_and_runs_imported_std_io_sync_future_task_errors", "std_future"),
    ("builds_and_runs_imported_std_io_sync_group_task_errors", "std_future"),
    ("builds_and_runs_imported_std_io_sync_cancellation_controls", "std_future"),
    ("builds_and_runs_imported_std_platform_thread_identity", "std_future"),
    ("builds_and_runs_imported_std_io_threaded_future_task", "std_future"),
    ("builds_and_runs_imported_std_io_threaded_future_task_errors", "std_future"),
    ("builds_and_runs_imported_std_io_threaded_typed_future_task", "std_future"),
    ("builds_and_runs_imported_std_io_threaded_group_tasks", "std_future"),
    ("builds_and_runs_imported_std_io_threaded_group_task_errors", "std_future"),
    ("builds_and_runs_imported_std_io_evented_future_task", "std_future"),
    ("builds_and_runs_imported_std_io_evented_future_task_errors", "std_future"),
    ("builds_and_runs_imported_std_io_evented_typed_future_task", "std_future"),
    ("builds_and_runs_imported_std_io_evented_group_tasks", "std_future"),
    ("builds_and_runs_imported_std_io_evented_group_task_errors", "std_future"),
    ("builds_and_runs_imported_std_platform_event_poll", "std_future"),

    ("builds_and_runs_imported_std_file_round_trip", "std_file"),
    ("builds_and_runs_imported_std_file_process_streams", "std_file"),
    ("builds_and_runs_imported_std_path_helpers", "std_file"),
    ("builds_and_runs_imported_std_file_stat_flags_and_errors", "std_file"),
    ("builds_and_runs_imported_std_file_directory_iteration", "std_file"),
    ("builds_and_runs_deterministic_file_indexer_example", "std_file"),

    ("builds_and_runs_a_native_host_executable_with_string_match", "e2e_struct_abi"),
    ("builds_and_runs_a_native_host_executable_with_structs", "e2e_struct_abi"),
    ("builds_and_runs_a_native_host_executable_with_mut_struct_param_calls", "e2e_struct_abi"),
    ("builds_and_runs_a_native_host_executable_with_inclusive_max_bound_range", "e2e_struct_abi"),
    ("builds_and_runs_a_native_host_executable_with_nested_pointer_field_write", "e2e_struct_abi"),
    ("builds_and_runs_a_native_host_executable_with_nested_struct_pointer_chain", "e2e_struct_abi"),
    ("builds_and_runs_a_native_host_executable_with_option_pointer_match_chain", "e2e_struct_abi"),
    ("builds_and_runs_a_native_host_executable_with_tag_match", "e2e_struct_abi"),
    ("builds_and_runs_a_native_host_executable_with_tag_struct_payload", "e2e_struct_abi"),
    ("builds_and_runs_a_native_host_executable_with_empty_tag_variant", "e2e_struct_abi"),
    ("builds_and_runs_a_native_host_executable_with_float_literals_and_ordered_comparisons", "e2e_struct_abi"),
    ("builds_and_runs_a_native_host_executable_with_float_proc_params_and_returns", "e2e_struct_abi"),
    ("builds_and_runs_a_native_host_executable_with_nested_float_struct_updates", "e2e_struct_abi"),
    ("builds_and_runs_a_native_host_executable_with_raylib_color_struct_abi", "e2e_struct_abi"),
    ("builds_and_runs_a_native_host_executable_with_raylib_vector4_struct_abi", "e2e_struct_abi"),
    ("builds_and_runs_a_native_host_executable_with_raylib_rectangle_struct_abi", "e2e_struct_abi"),
    ("builds_and_runs_a_native_host_executable_with_pointer_length_struct_abi", "e2e_struct_abi"),
    ("builds_and_runs_a_native_host_executable_with_bool_struct_abi", "e2e_struct_abi"),
    ("builds_and_runs_a_native_host_executable_with_nested_struct_abi", "e2e_struct_abi"),
    ("builds_and_runs_a_native_host_executable_with_mixed_float_plain_struct_abi", "e2e_struct_abi"),

    ("returns_diagnostics_for_invalid_input_before_requesting_mir", "diagnostics"),
    ("rejects_top_level_non_proc_main_during_native_build", "diagnostics"),
]
GROUP = dict(entries)
for _, _, name in test_entries:
    if name not in GROUP:
        GROUP[name] = 'misc'

# Identify non-test line ranges (helpers)
test_spans = set()
for s, e, _ in test_entries:
    for n in range(s - 1, e):
        test_spans.add(n)

# ── Write helpers.rs ──
def pub_for_line(line, brace_level):
    """Return 'pub(crate) ', 'pub ', or '' for a line at given brace level."""
    ls = line.lstrip()
    if brace_level == 0:
        if ls.startswith('trait ') or ls.startswith('pub trait '):
            return 'pub(crate) '
        if ls.startswith('fn ') or ls.startswith('pub fn '):
            return 'pub '
        if ls.startswith('static ') or ls.startswith('pub static '):
            return 'pub '
        if ls.startswith('const ') or ls.startswith('pub const '):
            return 'pub '
    return ''

with open(os.path.join(DST, 'helpers.rs'), 'w') as f:
    # Copy non-test content
    # Track multi-line use statements
    brace = 0
    in_use_block = False
    use_block_started = False
    for i in range(len(lines)):
        if i in test_spans:
            for ch in lines[i]:
                if ch == '{': brace += 1
                elif ch == '}': brace -= 1
            continue
        prev_brace = brace
        for ch in lines[i]:
            if ch == '{': brace += 1
            elif ch == '}': brace -= 1
        stripped = lines[i].strip()
        # Track multi-line use blocks
        if in_use_block:
            if stripped.rstrip().endswith(';'):
                in_use_block = False
            f.write(lines[i])
            continue
        if stripped.startswith('use ') or stripped.startswith('pub use '):
            if ';' not in stripped:
                in_use_block = True
            f.write('pub(crate) ' + lines[i])
            continue
        if not stripped:
            if prev_brace == 0:
                f.write(lines[i])
            continue
        if stripped.startswith('//'):
            f.write(lines[i])
            continue
        line = lines[i]
        prefix = pub_for_line(line, prev_brace)
        if prefix:
            line = prefix + line.lstrip()
        f.write(line.replace('super::', 'crate::'))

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
        f.write('use super::helpers::*;\n\n')
        for (start, end) in granges:
            for idx in range(start - 1, end):
                f.write(lines[idx].replace('super::', ''))

# ── mod.rs ──
topic_order = ['helpers', 'config_tests', 'project_tests', 'package_tests',
               'link_tests', 'e2e_basic', 'std_io', 'std_future', 'std_file',
               'e2e_struct_abi', 'diagnostics', 'misc']
with open(os.path.join(DST, 'mod.rs'), 'w') as f:
    for g in topic_order:
        if g in grouped or g == 'helpers':
            f.write(f'pub(crate) mod {g};\n')

n = sum(len(v) for v in grouped.values())
print(f"Found {n} tests across {len(grouped)} topic files")
