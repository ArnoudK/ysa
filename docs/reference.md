# YSA Language Reference

This document is the authoritative pre-1.0 language contract. Other documents
describe rationale, implementation architecture, or proposals. When they
conflict with this reference, this reference wins. A rule marked **planned** is
not part of the accepted language yet and must not be silently approximated by
the compiler.

YSA is currently defined for native Linux on x86_64 and AArch64. Version 0 may
change source and ABI rules without compatibility support.

## Source, declarations, and modules

Source is UTF-8. Comments begin with `;` and continue to the end of the line.
Declarations are name-first:

```ysa
constant :: 1
variable := 1
typed : i32 = 1
Point :: struct { x : i32, y : i32 }
main :: proc() i32 { return 0 }
```

`::` creates a non-reassignable binding. `:=` creates a reassignable inferred
binding. `: T :` creates a typed non-reassignable binding, `: T =` creates a
typed reassignable binding, and `: mut T =` additionally permits mutation of
owned subobjects.

Every file is a module. Imports are explicit and use only `@import`:

```ysa
local :: @import("./local.ysa")
math :: @import("math")
std :: @import("std")
```

Relative imports must begin with `.` and end in `.ysa`. A bare identifier names
a dependency declared in `ysa.toml`. Declaring a dependency never imports it.
The same canonical module has one identity even when referenced more than once.

Declarations are private to their defining module by default. Prefix a
declaration with `pub` to export it through an imported module value. The same
rule applies to nested declarations; private declarations are excluded from
member completion and cross-module use produces a located diagnostic suggesting
`pub`.

## Evaluation order

Expressions evaluate left to right. This includes call arguments, binary
operands, indexing operands, struct fields in source order, and allocation
arguments. A place expression is resolved before the value assigned to it is
evaluated.

`&&` and `||` short-circuit. Only the selected `match` arm executes. `orelse`
evaluates its right operand only for `none`; `catch` evaluates its block only
for an error.

Procedure calls complete before the surrounding expression continues. YSA has
no implicit asynchronous execution or hidden exception control flow.

## Values, initialization, and mutation

A local must be initialized before it is read. There is no observable
uninitialized value and no default zero initialization unless an API states it
explicitly. Invalid initialization must be diagnosed before native execution.

Bindings are immutable and non-reassignable unless their declaration grants
the corresponding capability. Reassignment, owned-field mutation, pointer
referent mutation, and slice element mutation are separate permissions.

Assignment targets use one place model: locals, fields, dereferences, and
indexes. Temporaries and call results are not places. The compiler diagnoses
the first missing capability at the assignment target.

## Integers and arithmetic

Integer types have the exact width and signedness in their name. Integer
conversions that can change value require an explicit cast.

Ordinary integer arithmetic is checked. Overflow, division by zero, invalid
shifts, and the signed minimum divided by `-1` trap with a source-located runtime
error. The compiler and MIR runtime must agree with native execution. Shift
counts must be within the left operand's bit width.

Comparisons produce `bool`. Integer division truncates toward zero. Signed
remainder has the sign of the dividend. YSA does not use C integer promotion.
Wrapping and saturating arithmetic are **planned explicit builtins**; ordinary
operators never silently select those behaviors.

## Flags

A flags type is a nominal bit set with an explicit unsigned representation:

```ysa
Access :: flags(u8) {
    read,
    write,
}
```

Members receive bits in declaration order, beginning at bit zero. `Access.read`
is a single-member value, `Access.{ read, write }` is a set literal, and
`Access.{}` is empty. `bAnd`, `bOr`, and `bXor` require two values of the same
flags type; flags do not implicitly convert to integers or to another flags
type. The intrinsic methods `has_all`, `has_any`, and `without` also require the
same nominal type. Flags are scalar values and use their backing integer in the
C ABI. A flags value is not a closed variant, so matching it is not exhaustive
over the declared members.

## Control flow and cleanup

`match`, `while`, and range `for` are statement-level control flow. `break` and
`continue` target the innermost loop.

`defer` registers a block in the current lexical block. Deferred blocks execute
in last-in-first-out order whenever that block exits, including `return` and
error propagation. A return value is evaluated and retained before cleanup
runs. Control transfer out of a deferred block (`return`, `try`, `break`,
`continue`, or `give`) is invalid.

## Options and errors

`?T` contains either `some T` or `none`. `E!T` contains either a value `T` or an
error from `E`. Neither converts implicitly to `T`.

`orelse` handles absence, `catch` handles an error, and `try` propagates an error
to the current procedure's compatible error-union return. Failure propagation
runs active deferred blocks. YSA has no exceptions and no implicit unwinding.

All paths that consume an option or error union must handle or propagate the
failure case. The compiler reports an unhandled value at its source use.

Public standard-library operations translate platform return codes and
thread-local error state immediately into typed error unions. Ambient helpers
such as `last_error`, `clear_error`, and raw integer error conversion are not
part of the supported facade. The explicit `std.platform` layer owns raw C ABI
bindings; higher layers must capture an operation's error before performing
cleanup that could overwrite platform state.

## Matching

Patterns are tested in source order and the first matching arm executes. `_` is
the wildcard. Integer ranges use `start..<end` for an exclusive boundary and
`start..=end` for an inclusive boundary. Empty and reversed ranges are located
errors. Bindings introduced by a pattern exist only in that arm.

Matches over closed domains must be exhaustive. Duplicate or subsumed arms are
unreachable and must be diagnosed. Exhaustiveness is implemented for booleans,
options, tags, errors, and target selectors; integer ranges still require `_`
because the integer domain is not inferred from a finite list of arms.
Patterns recurse through option payloads, tag and error-union payload slots, and
named struct fields. A guard follows the complete pattern with `if`; bindings
from every nested pattern are visible to that guard and its arm. Exhaustiveness
and unreachable-arm analysis use the same ordered recursive pattern tree as
compile-time execution, MIR, and native lowering.

## Memory, pointers, and aliasing

`^T` is a read-only pointer and `^mut T` permits writes to a valid referent.
Slices contain a pointer and length. Unknown-length array views contain a
pointer without a runtime length. Bounds checks are required when a length is
available.

A pointer is valid only while its allocation is live, correctly aligned, and
large enough for the accessed type. Dereferencing null, dangling, misaligned,
out-of-bounds, or provenance-invalid pointers is invalid. The language does not
grant C-style freedom to manufacture dereferenceable pointers from arbitrary
integers.

Multiple read aliases are permitted. Mutation through aliases is currently an
explicit programmer responsibility at low-level and FFI boundaries. A complete
static borrowing model is **planned**. Compiler optimizations must not assume
exclusive access that the type system has not established.

## Allocation and collection

Allocation is always explicit through an allocator value or allocator-specific
builtin. Ordinary expressions, conversions, calls, protocol dispatch, and I/O
do not allocate implicitly.

The C allocator requires explicit matching release. Arena storage lives until
the arena is released. GC storage is managed by YSA's exact nonmoving collector;
object addresses do not change during their lifetime. A collected pointer must
not be used afterward.

GC safepoints may occur only at compiler-designated operations. Native code
must expose exact roots through generated stack maps. Interior and traced edges
must follow the collector rules documented by the runtime; conservative pointer
guessing is not part of the language.

## Procedures, function values, and protocols

Procedures have statically checked parameter and result types. Arguments are
passed by value unless their type is a pointer or view. Evaluation order remains
left to right regardless of the native ABI.

Every procedure value has one runtime representation: a code pointer and an
environment pointer. Named noncapturing procedures carry a null environment.
Captures are explicit; YSA has no implicit lexical capture or implicit closure
allocation. `@closure(code, environment)` accepts a named environment-taking
procedure, removes its first parameter from the resulting callable type, and
stores the supplied non-GC environment pointer:

```ysa
Environment :: struct { offset: i32 }

add_offset :: proc(environment: ^mut Environment, value: i32) i32 {
    return environment^.offset + value
}

alloc :: @createAlloc(.c_alloc)
environment : mut ^mut Environment = alloc.create(Environment)
environment^.offset = 40
callback : proc(value: i32) i32 = @closure(add_offset, environment)
result :: callback(2)
alloc.free(environment)
```

The caller chooses and owns environment storage and must keep it alive through
the callable's final use. Stack and GC-managed environment pointers are
rejected. Indirect calls, threaded task values, and callback arguments
use the same two-pointer value. A C callback receives only the code pointer, so
a capturing callable is rejected at that boundary; stateful C callbacks use an
explicit userdata parameter plus a named noncapturing trampoline.

Protocol constraints use static dispatch by default. `@protocol(P)` constructs
the explicit dynamic type, and `@protocol(P, object_pointer)` erases a
conforming object behind that type. The runtime value is exactly two pointers:
the object and a compiler-generated immutable method table. Calls on the
dynamic value dispatch through declaration-order table slots; no static call is
silently converted to dynamic dispatch.

The object pointer remains caller-owned and must outlive every use of the
dynamic value. The compiler rejects stack and GC-managed objects because the
two-pointer value neither extends a stack lifetime nor owns a GC retention
root. Dynamic protocol methods require `Self` only in their first receiver
parameter; exposing the erased concrete type through another parameter or the
result is rejected. Dynamic implementations that use the GC are rejected at
MIR validation until the dynamic call ABI can carry the owning GC runtime.

## Compile time

Compile-time execution uses the same semantic types, control-flow rules, checked
arithmetic, and failure behavior as runtime execution. It may perform only
operations explicitly supported at compile time. Unsupported operations produce
located diagnostics; they do not fall back to a second evaluator.

Compile-time evaluation must be deterministic for the same source, target, and
locked dependency graph. Compiler-owned filesystem, environment, network, and
process access is forbidden unless exposed by a documented builtin.

## Threads and atomics

Thread creation, joining, synchronization, and event waiting are explicit
standard-library operations. GC-aware threads must register before executing
managed code and unregister after leaving it.

`@atomic(T)` provides atomic storage for `bool`, integer, and non-GC pointer
values. Atomic storage is initialized explicitly before sharing:

```ysa
counter : mut @atomic(u64) = @atomicInit(u64, 0)
previous : u64 = @atomicFetchAdd(^counter, 1, .acq_rel)
current : u64 = @atomicLoad(^counter, .acquire)
```

The operations are `@atomicLoad`, `@atomicStore`, `@atomicExchange`,
`@atomicCompareExchange`, `@atomicFetchAdd`, `@atomicFetchSub`,
`@atomicFetchAnd`, `@atomicFetchOr`, and `@atomicFetchXor`. Compare-exchange
returns the value observed before the operation; replacement occurs when that
value equals `expected`. Fetch operations return the previous value. Integer
fetch-add and fetch-sub use fixed-width two's-complement wrapping, matching the
atomic modification performed by the target.

Every operation requires one of `.relaxed`, `.acquire`, `.release`, `.acq_rel`,
or `.seq_cst`. Loads reject release orderings, stores reject acquire orderings,
and compare-exchange failure ordering cannot contain release semantics or be
stronger than its success ordering. The compiler preserves the requested
ordering and never silently weakens it.

Each atomic object has a single modification order. A release operation
synchronizes with an acquire operation that observes it; synchronizes-with plus
sequenced-before forms happens-before. Sequentially consistent operations also
participate in one total order consistent with happens-before. Concurrent
conflicting non-atomic accesses, or mixing ordinary and atomic access to the
same storage, is an invalid program. Initialization before the value is shared
is not an atomic access.

`std.sync` exposes allocator-owned opaque `Mutex` and `Condition` handles. Their
lifecycle is explicit: `mutex_create(alloc, ^out)` / `mutex_destroy(alloc,
mutex)` and `condition_create(alloc, ^out)` / `condition_destroy(alloc,
condition)`. Mutex lock/unlock and condition wait/signal/broadcast receive an
`Io` value and return `std.io.Error!void`. A successful condition wait atomically releases
the supplied mutex while blocked and reacquires it before returning; callers
must test their predicate in a loop because wakeups can be spurious. Native
storage is private to the Linux platform module, so initialized pthread objects
cannot be copied as YSA values.

GC-aware native threads are started directly from their owning collector:

```ysa
worker :: proc(arg: ^mut u8) ^mut u8 {
    gc :: @createGC()
    _ = gc.collect()
    return arg
}

gc :: @createGC()
handle : mut u64 = 0
status :: gc.spawn(worker, @null(^mut u8), ^handle)
std.thread.join(io, std.thread.Handle.{ id: handle }) catch |err| {
    return err
}
```

`gc.spawn` accepts only a named `proc(arg: ^mut u8) ^mut u8` entry that uses
the owning GC. It waits until the new native thread is registered before it
returns. The trampoline enters managed execution before calling user code,
publishes an empty final root state after the entry returns, waits out any
active collection, and unregisters before `join` completes. The owner must join
every spawned handle before its `GC` value leaves scope. Ordinary native calls
made by registered threads publish exact roots and leave managed execution even
when the immediate wrapper itself does not allocate through the GC.

## Foreign function interface

Foreign declarations use an explicit ABI such as `.c`. Only signatures validated
for the selected target may reach code generation. ABI validation covers scalar
widths, aggregate layout, calling convention, and GC-managed storage.

Ownership never transfers across FFI unless the declaration or wrapper says so.
Pointers are borrowed for the duration of a call by default. `.gc_unsafe`
permits explicitly call-borrowed managed storage and does not allow native code
to retain it after return.

Native dependency inputs are declared only through source-level `@link` values.
`@systemLibrary`, `@objectFile`, and `@libraryFile` are typed compile-time values;
target-specific selection uses ordinary compile-time `@target()` matching.

Noncapturing procedures with C-compatible parameter and result types can be
passed explicitly as callbacks in an extern C signature. Every callback
parameter has one named lifetime binding. A synchronous callback declaration
uses `@callbackBorrowed("callback", "userdata")`; native code may invoke that
callback and borrow its optional userdata only during the dynamic call. An API
that stores both values uses `@callbackRetained("callback", "userdata")`.
Bindings name actual procedure-typed and pointer-typed parameters, so misspelled,
duplicate, missing, and mismatched policies are located declaration errors.

At a call, the callback must be a statically known named noncapturing procedure.
Retained userdata cannot be GC-managed storage or a direct address into the
current stack frame. Its owner must keep explicitly allocated storage alive
through the native API's final callback use and release it afterward. `.gc_unsafe`
continues to mean a dynamic call-only GC borrow; it never permits retention.
Ownership does not transfer implicitly, and YSA currently provides no native
ownership-transfer annotation.

Capturing closures are never converted to C callbacks implicitly. A module can
declare a representation-hidden handle with `pub Handle :: opaque`. Other
modules may use `^Handle` in typed pointer and C FFI signatures, but cannot
construct `Handle`, access fields, use it by value, or cast its pointers. The
defining module may cast its pointers to implement a native wrapper.

C-variadic imports are written as an extern procedure type whose final marker
is `..`, for example `proc(format: [*]u8, ..) i32`. Every argument after the
fixed parameters must be wrapped in `@cVarArg(value)`. That conversion applies
the C default argument promotions (small integers and booleans to `i32`, and
`f32` to `f64`) explicitly in MIR and native lowering. YSA procedure
definitions cannot be variadic.

Native C exports are explicit top-level directives:

```ysa
@export(.c, "ysa_add", add)

add :: proc(left: i32, right: i32) i32 {
    return left + right
}
```

The third argument resolves to an ordinary local procedure by declaration
identity; it is not a string-based lookup. Export symbols and exported
procedures must be unique across the package. Export references participate in
definition, reference, rename, and semantic-token queries, and an exported
library procedure remains reachable without a `main` procedure.

An exported definition must be non-comptime, non-variadic, and use only the C
ABI types implemented for definitions on the selected target: `void`, booleans,
fixed-width integers, floats, raw pointers, unknown-length pointer arrays, and
noncapturing C-compatible procedure values. By-value aggregates are rejected
until definition-side aggregate ABI lowering is implemented. Exported bodies
cannot enable or expose the YSA garbage collector. Every rejected export is
reported at its source directive; YSA declaration names and unexported layouts
are not a stable C ABI.

## Diagnostics and invalid programs

Invalid source must never crash the compiler. Every user-facing error or warning
has a source path and span when it originates in source. It explains the
violated rule. It can suggest a valid correction when one is unambiguous.

Malformed internal MIR is rejected by validation before interpretation or code
generation. Internal invariant failures are compiler bugs, not language
behavior. The MIR runtime, x86_64 backend, and AArch64 backend must agree for
every case marked as part of the conformance corpus.
