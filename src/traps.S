# SysV x86-64, no red zone. All interrupt gates clear IF. The CPU pushes
# SS, RSP, RFLAGS, CS, RIP in long mode, plus an error for some exceptions.
.section .text
.macro vector n
.Ltrap\n:
    .if (\n != 8) && (\n < 10 || \n > 14) && (\n != 17) && (\n != 21) && (\n != 29) && (\n != 30)
        push 0
    .endif
    push \n
    jmp .Lcommon
    .pushsection .rodata
    .quad .Ltrap\n
    .popsection
.endm
.pushsection .rodata
.balign 8
.global trap_vectors
trap_vectors:
.popsection
.irp n,0,1,2,3,4,5,6,7,8,9,10,11,12,13,14,15,16,17,18,19,20,21,22,23,24,25,26,27,28,29,30,31,32,33,34,35,36,37,38,39,40,41,42,43,44,45,46,47,128,242
    vector \n
.endr

.Lcommon:
    cld
    push rax
    push rbx
    push rcx
    push rdx
    push rsi
    push rdi
    push rbp
    push r8
    push r9
    push r10
    push r11
    push r12
    push r13
    push r14
    push r15
    test byte ptr [rsp + 18*8], 3
    jnz .Lfrom_user

    # Asynchronous kernel IRQs must preserve even caller-saved XMM registers.
    mov r12, rsp
    mov rdi, rsp
    mov rsi, cr2
    and rsp, -16
    sub rsp, 512
    fxsave64 [rsp]
    call kernel_trap
    fxrstor64 [rsp]
    mov rsp, r12
    jmp .Lrestore

# A user trap always returns to the *caller* of enter_user. No Rust code
# runs with a user's SIMD state, DF or stack. One saved continuation per CPU.
.Lfrom_user:
    mov rsi, rsp
    # GDTR is CPU-local and cannot be changed by a user segment load.
    sub rsp, 16
    sgdt [rsp]
    mov rsp, [rsp + 2]
    mov rsp, [rsp + 64]
    mov rdi, [rsp + 512]
    fxsave64 [rdi]
    fxrstor64 [rsp]
    mov ax, 0x10
    mov ds, ax
    mov es, ax
    mov ss, ax
    xor eax, eax
    mov fs, ax
    mov gs, ax
    add rdi, 512
    mov ecx, 22
    rep movsq
    mov rax, cr2
    add rsp, 520
    pop r15
    pop r14
    pop r13
    pop r12
    pop rbx
    pop rbp
    ret

.global enter_user
enter_user:
    cli
    push rbp
    push rbx
    push r12
    push r13
    push r14
    push r15
    push rdi
    sub rsp, 512
    sgdt [rsp]
    mov rax, [rsp + 2]
    mov [rax + 64], rsp
    fxsave64 [rsp]
    fxrstor64 [rdi]
    mov ax, 0x23
    mov ds, ax
    mov es, ax
    xor eax, eax
    mov fs, ax
    mov gs, ax
    lea rsp, [rdi + 512]
.Lrestore:
    pop r15
    pop r14
    pop r13
    pop r12
    pop r11
    pop r10
    pop r9
    pop r8
    pop rbp
    pop rdi
    pop rsi
    pop rdx
    pop rcx
    pop rbx
    pop rax
    add rsp, 16
    iretq
