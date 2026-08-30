SECTIONS
{
  .llvm_stackmaps :
  {
    __ysa_stackmaps_start = .;
    KEEP(*(.llvm_stackmaps))
    __ysa_stackmaps_end = .;
  }
}
INSERT AFTER .rodata;
