# Linux x86-64 ABI-only probes; no SDK, libc or header patching.
# A and B run on a host too. X is an explicit wrong-entry test for RustOS.
.section .text
.global _start
_start:
    cmpq $2, (%rsp)
    jne bad
    mov 16(%rsp), %rax
    movzbl (%rax), %ebp
    cmp $'K', %ebp
    je kernel_read
    cmp $'R', %ebp
    je readonly_write
    cmp $'X', %ebp
    je wrong_entry
    cmp $'A', %ebp
    je setup
    cmp $'B', %ebp
    jne bad
setup:
    lea slots(,%rbp,8), %rsi     # different FS bases on two concurrent jobs
    mov %rbp, (%rsi)
    mov $158, %eax               # arch_prctl(ARCH_SET_FS)
    mov $0x1002, %edi
    syscall
    test %rax, %rax
    jnz bad
    mov $32, %r12d
repeat:
    mov $400000, %ecx
poll:
    cmp %rbp, %fs:0
    jne bad
    dec %ecx
    jnz poll
    mov $1, %eax                 # zero-length write does a real syscall
    mov $1, %edi
    xor %edx, %edx
    syscall
    test %rax, %rax
    jnz bad
    cmp %rbp, %fs:0
    jne bad
    dec %r12d
    jnz repeat
    cmp $'B', %ebp
    jne emit
    xor %eax, %eax
    xor %edi, %edi
    lea buf(%rip), %rsi
    mov $1, %edx
    syscall
    cmp $1, %rax
    jne bad
    cmpb $'A', buf(%rip)
    jne bad
emit:
    lea slots(,%rbp,8), %rsi
    mov $1, %eax
    mov $1, %edi
    mov $1, %edx
    syscall
    cmp $1, %rax
    jne bad
ok:
    xor %edi, %edi
    jmp done
bad:
    mov $42, %edi
done:
    mov $60, %eax
    syscall
    ud2
wrong_entry:
    mov $3, %eax                 # RustOS PID not exposed to a Linux process
    int $0x80
    cmp $-38, %rax
    jne bad
    mov $1, %eax
    mov $1, %edi
    mov $0x100000, %esi          # write(1, kernel_text, 1)
    mov $1, %edx
    syscall
    cmp $-14, %rax
    jne bad
    jmp ok
kernel_read:
    mov 0x100000, %rax
    jmp bad
readonly_write:
    movb $0, _start(%rip)
    jmp bad
.section .bss
.p2align 3
slots: .skip 1024
buf: .skip 1
.section .note.GNU-stack,"",@progbits
