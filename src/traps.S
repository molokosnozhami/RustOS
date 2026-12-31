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

# Long-mode SYSCALL sets RCX=user RIP and R11=user RFLAGS but does not
# change RSP. FMASK has cleared IF, TF, AC, DF. Never push on the caller's
# stack. GS is swapped back immediately after constructing a normal frame.
.global linux_entry
linux_entry:
    swapgs
    lfence
    mov qword ptr gs:[96], rsp
    mov rsp, qword ptr gs:[88]
    push 0x23
    push qword ptr gs:[96]
    swapgs
    push r11
    push 0x2b
    push rcx
    push 0
    push 129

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
    mov rsp, [rsp + 80]
    mov rdi, [rsp + 512]
    fxsave64 [rdi]
    fxrstor64 [rsp]
    # Only arch_prctl can install a nonzero base. Save the actual MSR,
    # even if a segment reload cleared it, and scrub it before kernel Rust.
    cmp qword ptr [rdi + 688], 0
    je .Lno_tls
    mov ecx, 0xc0000100
    rdmsr
    mov [rdi + 688], eax
    mov [rdi + 692], edx
    xor eax, eax
    xor edx, edx
    wrmsr
.Lno_tls:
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
    mov [rax + 80], rsp
    fxsave64 [rsp]
    fxrstor64 [rdi]
    mov ax, 0x23
    mov ds, ax
    mov es, ax
    xor eax, eax
    mov fs, ax
    mov gs, ax
    # Loading a null selector can reset FS_BASE. Restore the MSR last.
    cmp qword ptr [rdi + 688], 0
    je .Lno_restore_tls
    mov eax, [rdi + 688]
    mov edx, [rdi + 692]
    mov ecx, 0xc0000100
    wrmsr
.Lno_restore_tls:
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
