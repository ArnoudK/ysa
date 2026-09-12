// Capture integer roots while preserving the Windows x64 ABI and unwind metadata.
.global ysa_gc_collect
.seh_proc ysa_gc_collect
ysa_gc_collect:
sub rsp, 168
.seh_stackalloc 168
mov [rsp + 32], rax
mov [rsp + 40], rbx
.seh_savereg rbx, 40
mov [rsp + 48], rcx
mov [rsp + 56], rdx
mov [rsp + 64], rsi
.seh_savereg rsi, 64
mov [rsp + 72], rdi
.seh_savereg rdi, 72
mov [rsp + 80], rbp
.seh_savereg rbp, 80
mov [rsp + 96], r8
mov [rsp + 104], r9
mov [rsp + 112], r10
mov [rsp + 120], r11
mov [rsp + 128], r12
.seh_savereg r12, 128
mov [rsp + 136], r13
.seh_savereg r13, 136
mov [rsp + 144], r14
.seh_savereg r14, 144
mov [rsp + 152], r15
.seh_savereg r15, 152
.seh_endprologue
lea rax, [rsp + 176]
mov [rsp + 88], rax
mov rax, [rsp + 168]
mov [rsp + 160], rax
lea rcx, [rsp + 32]
call ysa_gc_collect_impl
mov rbx, [rsp + 40]
mov rsi, [rsp + 64]
mov rdi, [rsp + 72]
mov rbp, [rsp + 80]
mov r12, [rsp + 128]
mov r13, [rsp + 136]
mov r14, [rsp + 144]
mov r15, [rsp + 152]
add rsp, 168
ret
.seh_endproc

.global ysa_gc_safepoint_poll
.seh_proc ysa_gc_safepoint_poll
ysa_gc_safepoint_poll:
sub rsp, 168
.seh_stackalloc 168
mov [rsp + 32], rax
mov [rsp + 40], rbx
.seh_savereg rbx, 40
mov [rsp + 48], rcx
mov [rsp + 56], rdx
mov [rsp + 64], rsi
.seh_savereg rsi, 64
mov [rsp + 72], rdi
.seh_savereg rdi, 72
mov [rsp + 80], rbp
.seh_savereg rbp, 80
mov [rsp + 96], r8
mov [rsp + 104], r9
mov [rsp + 112], r10
mov [rsp + 120], r11
mov [rsp + 128], r12
.seh_savereg r12, 128
mov [rsp + 136], r13
.seh_savereg r13, 136
mov [rsp + 144], r14
.seh_savereg r14, 144
mov [rsp + 152], r15
.seh_savereg r15, 152
.seh_endprologue
lea rax, [rsp + 176]
mov [rsp + 88], rax
mov rax, [rsp + 168]
mov [rsp + 160], rax
lea rcx, [rsp + 32]
call ysa_gc_safepoint_poll_impl
mov rbx, [rsp + 40]
mov rsi, [rsp + 64]
mov rdi, [rsp + 72]
mov rbp, [rsp + 80]
mov r12, [rsp + 128]
mov r13, [rsp + 136]
mov r14, [rsp + 144]
mov r15, [rsp + 152]
add rsp, 168
ret
.seh_endproc
