.text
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
    movl $60, %eax
    movl $125, %edi
    syscall
    ud2
.size __segel_trap, .-__segel_trap

/* Simple bump allocator: a 1 MiB heap with no free (reclaimed on exit).
   malloc returns the current bump pointer and advances it; free is a no-op. */
.data
.globl __segel_heap_start
__segel_heap_start:
    .zero 1048576
.globl __segel_bump_ptr
__segel_bump_ptr:
    .quad __segel_heap_start

.text
.globl malloc
.hidden malloc
.type malloc,@function
malloc:
    movq %rdi, %rax
    addq $15, %rax
    andq $-16, %rax
    movq __segel_bump_ptr(%rip), %rcx
    movq %rcx, %rdx
    addq %rax, %rcx
    movq %rcx, __segel_bump_ptr(%rip)
    movq %rdx, %rax
    ret
.size malloc, .-malloc

.globl free
.hidden free
.type free,@function
free:
    ret
.size free, .-free

.section .note.GNU-stack,"",@progbits
