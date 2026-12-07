.text

/* SysV arguments: pointer and length. Returns Result payload in rax, tag in rdx. */
#ifdef SEGEL_STDIN
.globl __segel_read
.hidden __segel_read
.type __segel_read,@function
__segel_read:
    xorl %eax, %eax
    testq %rsi, %rsi
    jz .Lsuccess
    movq %rsi, %rdx
    movq %rdi, %rsi
    xorl %edi, %edi
    syscall
    testq %rax, %rax
    js .Lerror
    jmp .Lsuccess
.size __segel_read, .-__segel_read
#endif

#ifdef SEGEL_STDOUT
.globl __segel_write
.hidden __segel_write
.type __segel_write,@function
__segel_write:
    xorl %eax, %eax
    testq %rsi, %rsi
    jz .Lsuccess
    movq %rsi, %rdx
    movq %rdi, %rsi
    movl $1, %edi
    movl $1, %eax
    syscall
    testq %rax, %rax
    js .Lerror
    jz .Lwould_block
    jmp .Lsuccess
.size __segel_write, .-__segel_write

.globl __segel_ignore_sigpipe
.hidden __segel_ignore_sigpipe
.type __segel_ignore_sigpipe,@function
__segel_ignore_sigpipe:
    movl $13, %edi                 /* SIGPIPE */
    leaq .Lignore_action(%rip), %rsi
    xorl %edx, %edx
    movl $8, %r10d                 /* kernel sigset size */
    movl $13, %eax                 /* rt_sigaction */
    syscall
    ret
.size __segel_ignore_sigpipe, .-__segel_ignore_sigpipe
.section .rodata
.p2align 3
.Lignore_action:
    .quad 1, 0, 0, 0               /* SIG_IGN, flags, restorer, mask */
.text
#endif

.Lsuccess:
    xorl %edx, %edx
    ret

.Lerror:
    cmpq $-1, %rax                 /* EPERM */
    je .Ldenied
    cmpq $-13, %rax                /* EACCES */
    je .Ldenied
    cmpq $-4, %rax                 /* EINTR */
    je .Linterrupted
    cmpq $-11, %rax                /* EAGAIN */
    je .Lwould_block
    cmpq $-9, %rax                 /* EBADF */
    je .Lclosed
    cmpq $-32, %rax                /* EPIPE */
    je .Lclosed
    movl $4, %eax                  /* IoError.Other */
    jmp .Lerr_tag
.Ldenied:
    xorl %eax, %eax
    jmp .Lerr_tag
.Linterrupted:
    movl $1, %eax
    jmp .Lerr_tag
.Lwould_block:
    movl $2, %eax
    jmp .Lerr_tag
.Lclosed:
    movl $3, %eax
.Lerr_tag:
    movl $1, %edx
    ret

.section .note.GNU-stack,"",@progbits
