#!/usr/bin/env python3
import os

SRC = os.path.join(os.path.dirname(__file__), '..', 'crates', 'ysa-sema', 'src', 'model.rs')
DST = os.path.join(os.path.dirname(__file__), '..', 'crates', 'ysa-sema', 'src', 'model')
os.makedirs(DST, exist_ok=True)

with open(SRC) as f:
    lines = f.readlines()

def extract(first, last):
    return lines[first - 1:last]

# Verified boundaries: each (attr+doc+item) unit is wholly within one file.
TOPICS = [
    ('primitives', [(1, 221)]),
    ('keys', [
        (222, 336),
        (2120, 2130),
        (2700, 2774),
    ]),
    ('module', [
        (337, 415),
        (1732, 1755),
        (2402, 2474),
    ]),
    ('decl', [
        (416, 733),
        (1768, 1814),
    ]),
    ('expr', [
        (734, 1065),
        (1066, 1145),
    ]),
    ('types', [
        (1146, 1358),
        (1815, 1935),
        (2131, 2258),
        (2316, 2329),
    ]),
    ('values', [(1359, 1413)]),
    ('analysis', [(1414, 1631)]),
    ('table', [
        (1632, 1731),
        (1756, 1767),
        (2330, 2401),
        (2475, 2699),
    ]),
    ('utils', [
        (1936, 2119),
        (2259, 2315),
    ]),
]

CI = 'use crate::*;\nuse std::{collections::HashMap, sync::Arc};\nuse smallvec::SmallVec;\nuse ysa_diagnostics::{Diagnostic, Span};\nuse ysa_syntax as syntax;\n\n'

for name, ranges in TOPICS:
    with open(os.path.join(DST, f'{name}.rs'), 'w') as f:
        f.write('#![allow(unused_imports)]\n')
        if name != 'primitives':
            f.write(CI)
        else:
            f.write('use crate::*;\n' + CI)
        for (a, b) in ranges:
            for line in extract(a, b):
                if name == 'primitives' and a == 1 and line.strip().startswith('use '):
                    continue
                f.write(line)

modules = ['primitives', 'keys', 'module', 'decl', 'expr', 'types', 'values', 'analysis', 'table', 'utils']
with open(os.path.join(DST, 'mod.rs'), 'w') as f:
    for m in modules:
        f.write(f'pub(crate) mod {m};\n')
    f.write('\n')
    for m in modules:
        f.write(f'pub use {m}::*;\n')

# Verify
covered = set()
for name, rs in TOPICS:
    for a, b in rs:
        for i in range(a, b+1):
            assert i not in covered, f"OVERLAP at {i}"
            covered.add(i)
uncovered = [i for i in range(1, len(lines)+1) if i not in covered and lines[i-1].strip()]
assert not uncovered, f"GAPS: {uncovered[:10]}"
print(f"OK: {len(TOPICS)} files, all lines covered without overlap")
