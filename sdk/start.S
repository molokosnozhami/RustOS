.section .text.start,"ax"
.global _start
_start:
    mov (%rsp),%rdi
    lea 8(%rsp),%rsi
    lea 16(%rsp,%rdi,8),%rdx
    call app_main
    mov %eax,%edi
    mov $SYS_EXIT,%eax
    int $0x80
    ud2
.section .text.strlen,"ax"
.global strlen
strlen:
    xor %eax,%eax
1:  cmpb $0,(%rdi,%rax)
    je 2f
    inc %rax
    jmp 1b
2:  ret
.section .text.memops,"ax"
.intel_syntax noprefix
#include "../src/memops.S"
.att_syntax prefix
.section .note.GNU-stack,"",@progbits
