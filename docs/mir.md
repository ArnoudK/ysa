# YSA MIR Direction

YSA MIR is the runtime-facing IR between semantic analysis and execution backends.

Its job is to be:

- typed,
- explicit,
- control-flow oriented,
- usable by both the runtime interpreter and LLVM lowering.

## Current Direction

The compiler is moving MIR toward these rules:

- functions own typed locals,
- locals are referenced by `LocalId`, not by name strings,
- addressable storage is represented by `Place`,
- field access lowers to field-index projections,
- expression trees are lowered into `Operand` and `Rvalue`,
- basic blocks own statements plus a terminator.

## Core Shapes

`MirModule`
- source path
- struct shape table
- functions

`MirStruct`
- field types in source order

`MirFunction`
- name
- canonical function name
- dense function identity from its index in the MIR module
- locals
- blocks
- return type

`BasicBlock`
- block id
- statements
- terminator

`Local`
- source name
- type
- mutability

`Place`
- local id
- projections

`Projection`
- `Field(u32)`

`Operand`
- constants
- copy from a place
- builtin placeholder only where lowering is not implemented yet

`Rvalue`
- `Use`
- `Binary`
- `AggregateStruct`
- `Call`

`Terminator`
- `Return`
- `Goto`
- `Switch`
- call terminators later

## Validation Boundary

MIR is validated before interpretation and before either LLVM emission path.
Validation rejects malformed block identities, missing branch targets, invalid
local or function references, impossible parameter counts, functions without an
entry block, and returns whose value shape disagrees with the declared return
type. Failures identify the canonical function and basic block and are returned
as compiler errors; a backend does not guess how to repair malformed MIR.

## Struct Rule

MIR should not store byte offsets for fields.

It should store field indices only.
Actual byte offsets come from semantic layout data during interpretation or LLVM lowering.

That keeps MIR target-independent while still matching the default C-style struct layout model.

## Current Control Flow

`match` now lowers to `Switch` terminators plus explicit arm and join blocks.

That means MIR has started the real transition from straight-line lowering to CFG-based lowering:

- arm dispatch is explicit,
- fallthrough becomes `Goto`,
- the runtime interpreter follows block-to-block control flow,
- LLVM lowering can target the same structure later.

Direct procedure calls now lower to explicit `Call` rvalues. Internal callees use dense MIR
function IDs; extern callees keep their link symbol because that is already a backend boundary.
The runtime interpreter executes those calls recursively using the same MIR function list and local/parameter model.

## Immediate Next Steps

1. Replace remaining compile-time-only builtin placeholders with real lowering where runtime behavior is required.
2. Grow `match` beyond literal and wildcard patterns.
3. Add more general branch/control-flow constructs on the same CFG model.
4. Decide whether calls should stay as `Rvalue::Call` or move to terminator-form for more advanced control flow.
5. Lower LLVM only from this MIR, never directly from sema.
