.text
#ifndef SEGEL_APPLICATION
.globl _start
.type _start,@function
_start:
    andq $-16, %rsp
#ifdef SEGEL_STDOUT
    call __segel_ignore_sigpipe
    testq %rax, %rax
    jne .Lhost_startup_failed
#endif
    call segel_entry
    movl %eax, %edi
    movl $60, %eax
    syscall
    ud2
#ifdef SEGEL_STDOUT
.Lhost_startup_failed:
    movl $126, %edi
    movl $60, %eax
    syscall
    ud2
#endif
.size _start, .-_start
#endif

/* Rust source spans and trap kind as three little-endian u32 values. */
.globl __segel_trap
.hidden __segel_trap
.type __segel_trap,@function
__segel_trap:
    subq $16, %rsp
    movl $0x314c4753, 0(%rsp)
    movl %edi, 4(%rsp)
    movl %esi, 8(%rsp)
    movl %edx, 12(%rsp)
    movl $1, %eax
    movl $2, %edi
    movq %rsp, %rsi
    movl $16, %edx
    syscall
#ifdef SEGEL_APPLICATION
    movl $125, %edi
    subq $8, %rsp
    call exit@PLT
#else
    movl $60, %eax
    movl $125, %edi
    syscall
#endif
    ud2
.size __segel_trap, .-__segel_trap

/* Anonymous zero-filled mappings. The caller checks the configured size limit. */
.globl __segel_alloc
.hidden __segel_alloc
.type __segel_alloc,@function
__segel_alloc:
    testq %rdi, %rdi
    jz .Lempty_allocation
#ifdef SEGEL_HEAP_BUDGET
    cmpq .Lheap_remaining(%rip), %rdi
    ja .Lallocation_failed
#endif
    movq %rdi, %rsi
    xorl %edi, %edi
    movl $3, %edx
    movl $0x22, %r10d
    movq $-1, %r8
    xorl %r9d, %r9d
    movl $9, %eax
    syscall
    cmpq $-4095, %rax
    jae .Lallocation_failed
#ifdef SEGEL_HEAP_BUDGET
    subq %rsi, .Lheap_remaining(%rip)
#endif
    ret
.Lempty_allocation:
    movl $1, %eax
    ret
.Lallocation_failed:
    xorl %eax, %eax
    ret
.size __segel_alloc, .-__segel_alloc

.globl __segel_release
.hidden __segel_release
.type __segel_release,@function
__segel_release:
    testq %rdi, %rdi
    jz .Lreleased
    testq %rsi, %rsi
    jz .Lreleased
    movl $11, %eax
    syscall
#ifdef SEGEL_HEAP_BUDGET
    addq %rsi, .Lheap_remaining(%rip)
#endif
.Lreleased:
    ret
.size __segel_release, .-__segel_release

#ifdef SEGEL_HEAP_BUDGET
.pushsection .data
.balign 8
.Lheap_remaining:
    .quad SEGEL_HEAP_BUDGET
.popsection
#endif

/* LLVM may lower verified fixed-frame copies and fills to these SysV calls. */
#ifndef SEGEL_APPLICATION
.globl memcpy
.hidden memcpy
.type memcpy,@function
memcpy:
    movq %rdi, %rax
    movq %rdx, %rcx
    rep movsb
    ret
.size memcpy, .-memcpy

.globl memset
.hidden memset
.type memset,@function
memset:
    movq %rdi, %r8
    movq %rdx, %rcx
    movl %esi, %eax
    rep stosb
    movq %r8, %rax
    ret
.size memset, .-memset

.globl memcmp
.hidden memcmp
.type memcmp,@function
memcmp:
    xorl %eax, %eax
    testq %rdx, %rdx
    jz .Lmemcmp_done
    movq %rdx, %rcx
    repe cmpsb
    movzbl -1(%rdi), %eax
    movzbl -1(%rsi), %edx
    subl %edx, %eax
.Lmemcmp_done:
    ret
.size memcmp, .-memcmp
.globl bcmp
.hidden bcmp
.set bcmp, memcmp
#endif

.section .note.GNU-stack,"",@progbits
