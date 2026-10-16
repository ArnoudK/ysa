# Standard-library design

This document records design decisions for the YSA standard library.
The API guides describe current behavior. Decisions here can require migrations
that the [roadmap](roadmap-tigerstyle.md) still tracks as unfinished.

## Explicit allocator arguments

Standard containers take a `std.mem.Allocator` argument on each operation that
can allocate, reallocate, or release storage. They do not retain an allocator
provided during initialization. Empty initialization does not allocate and
requires no allocator argument. An initializer that allocates takes an allocator.

Operations that only access existing storage require no allocator argument.
Examples include reading, sorting, and clearing while retaining capacity.
An operation that can grow storage takes an allocator even when a particular
call fits within the existing capacity.

Reallocation and release must use the allocator that owns the existing storage.
Passing a different allocator does not transfer ownership. Callers must keep the
allocator's context alive until its allocations are released.

Use one container API. Do not provide parallel variants that store an allocator
and variants that take one per operation. Allocation failure returns an error;
a collection remains valid when a growth request fails.

An object that allocates during background work can need a retained allocator.
Such an API must document why it retains the allocator and how long its context
must remain alive. This is a lifecycle requirement, not the container default.

## Compiler boundary

The allocation API must have no compiler special cases for allocator types or
their method names. `std.mem.Allocator` re-exports the ordinary `Allocator` struct
from the built-in module. Its methods are written in YSA and use normal lookup.
The built-in GC constructor must return a struct with an ordinary `allocator()`
method. The returned value must work with APIs that accept `std.mem.Allocator`.
The chosen call form is `gc.allocator()`, with no allocator type argument.

`@createGC()` now returns the built-in `Gc` struct. Its ordinary
`allocator()` method returns the shared `Allocator` value. The value carries
the owning runtime handle as context and GC-specific allocation callbacks;
forwarding the value preserves that identity at runtime. All allocator methods
use ordinary YSA calls. The compiler has no special allocator value type or
allocation, reallocation, and release instructions.

### Agreed GC contract

The language uses one pointer and slice model for manual and GC allocation.
Pointer types contain no allocator policy or GC ownership flag.
When GC is enabled, typed reference slots participate in exact root tracking.
The collector retains only allocations that it owns. It does not scan integers
or byte buffers for possible addresses.

Shared allocation requests must carry element layout and reference-tracing
metadata. Type metadata must not require a collector or name an allocator type.
Generated heap tracers already receive a visitor callback from the collector.
They visit typed references, including fixed arrays and closure environments.
Fixed-array visitors use counted loops, so array length does not expand generated code.
Tagged values expose only their active payload to the visitor. Mutators and
tracers use atomic accesses for the discriminant and reference fields.
The shared `Layout` struct and `@typeTrace(T)` provide this metadata without GC.
Native code now uses typed root frames for live reference slots, and GC-backed
shared allocator callbacks pass the trace metadata to both native runtimes.

GC-backed `free` leaves reclamation to collection. GC-backed `realloc` allocates
zeroed storage and copies the shared prefix. Existing references to the old
allocation remain valid until that allocation becomes unreachable.
An allocation failure leaves the old allocation unchanged.

The hosted native reallocator keeps the old block marked during a concurrent
collection and does not poll between reading and copying it. Both native runtimes
check that the old pointer names a live allocation and that the requested old
size fits it. Allocator calls use ordinary procedure semantics; ownership
contracts for custom allocators remain roadmap work.

## Implementation status

`Vec`, `Queue`, `Map`, `Set`, `Buffer`, and the text builder implement this
convention. Their callers, examples, and API guides use allocator arguments on
growth and release. Formatting, JSON, logging, path joining, and HTTP response
helpers pass the allocator through and report allocation errors.
Byte cloning, shell argument storage, Linux DNS scratch buffers, process spawn
buffers, and synchronization handles use fallible typed allocation.
Linux environment mutation uses the ordinary runtime allocator for each
replacement snapshot. The library releases the old snapshot; compiler shims
only exchange process environment state.
Fixed-size pathname buffers and DNS test data use local arrays initialized
with `@splat`.
Applications use `std.mem.default_allocator()` or construct their own
`std.mem.Allocator` value.

`Vec`, `Queue`, `Map`, and `Set` use the typed allocator operations for storage.
The allocator calculates element sizes and alignment, including user-defined
aggregates from another module. Containers retain their capacity-growth checks.

Map and Set release temporary allocations if growth fails before replacing live
storage. Buffer growth preserves its existing contents on allocation failure.
The text builder reserves an entire scalar before appending its UTF-8 bytes.
The [collections guide](collections.md) describes the API.
