# LLVM Backend

`ysa-backend-llvm` is the only compiler crate that uses LLVM or Inkwell. It
accepts validated MIR and emits LLVM IR or an object file.

The backend emits code for every native target in the
[platform support matrix](../README.md#platform-support). The workspace uses
LLVM 23 through Inkwell. `ysa-target` supplies target triples and pointer sizes.

## Lowering

The backend performs these operations:

1. Validate the MIR module.
2. Create the selected target machine.
3. Declare aggregate layouts and procedures.
4. Lower procedure bodies and the native entry wrapper.
5. Add GC support functions when the module uses the collector.
6. Run LLVM verification.
7. Emit LLVM IR or a target object file.

Semantic and MIR types are the source of truth for layout. The backend does not
read semantic syntax or compute a second layout.

Development builds emit source-based debug information. Release builds enable
the optimized LLVM pipeline.

## Native ABI

The backend lowers native calls, noncapturing C callbacks, explicit exports,
and supported scalar C definitions. Semantic and
MIR validation reject unsupported ABI shapes before object emission.

The driver discovers the native linker, compiler, sysroot, runtime paths, and
LLVM library from explicit target options or the installed toolchain. Missing
required tools produce a clear build error.

## Garbage Collection

GC-enabled procedures register typed root slots in stack-owned frames.
Generated tracers visit live reference fields. The collector does not scan
integers or byte storage for possible addresses.
LLVM inserts cooperative polls before optimizing loop control flow.

The runtime registers each managed thread. Native-call transitions publish
exact roots and leave managed execution. The collector uses short initial and
final stops while concurrent marking runs between them.

Heap GC loads, stores, and bulk operations use atomic edges and an insertion
barrier. Explicit atomic pointer writes also publish through this barrier.
Pointer types do not encode allocator ownership. `.gc_unsafe` permits a managed
borrow for one native call and pauses collection; native code must not retain
that storage.

The backend must not introduce undefined behavior for safe YSA operations. FFI
is the only boundary that can depend on external memory and concurrency rules.

## Build And Execution

`ysa-driver` links emitted objects with source-declared native inputs and the
required YSA allocation runtime. Host binaries run directly. AArch64
development runs can use an explicit runner or the discovered QEMU tool.

Kernel-direct output uses one backend-generated CRT on both Linux architectures. Its
`_start` reads the initial stack and enters `ysa_kernel_main`. Static output has
no ELF interpreter. Dynamic kernel-direct output uses PIC objects and a PIE
link, embeds the configured target loader in `PT_INTERP`, and still links with
`-nostdlib`. Shared outputs carry an explicit SONAME.

The [platform support matrix](../README.md#platform-support) lists where each
target's native checks run.

## Verification

Backend unit tests cover MIR lowering and invalid-MIR rejection. The discovered
end-to-end corpus compares interpreter and native results when both modes apply.
No sanitizer job exists yet; the C and FFI boundaries are covered only by the
end-to-end corpus and the native runtime matrix.
