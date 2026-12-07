.text
.globl _start
.type _start,@function
_start:
    andq $-16, %rsp
    call segel_entry
    movl %eax, %edi
    movl $60, %eax
    syscall
    ud2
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

.section .note.GNU-stack,"",@progbits
