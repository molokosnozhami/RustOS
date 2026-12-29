# Position independent Ring 3 probes. Each image gets private RX and RW
# pages at the same virtual addresses. No kernel addresses are called.
.pushsection .rodata.apps,"a"
.balign 16
.global apps_start, apps_end
apps_start:
    cmp edi, 2
    jb .Lcompute
    je .Lperiodic
    cmp edi, 3
    je .Levent
    cmp edi, 4
    je .Lexit42
    cmp edi, 5
    je .Lchild
    cmp edi, 6
    je .Lparent
    cmp edi, 7
    je .Lorphan
    cmp edi, 8
    je .Lhello
    cmp edi, 9
    je .Lkernel
    cmp edi, 10
    je .Lguard
    cmp edi, 11
    je .Lcode
    cmp edi, 12
    je .Lillegal
    cmp edi, 13
    je .Lport
    cmp edi, 14
    je .Lcr3
    cmp edi, 15
    je .Lvga
    cmp edi, 16
    je .Lnx
    cmp edi, 17
    je .Ldivide
    cmp edi, 18
    je .Lreader
    ud2

.Lcompute:
    # One getpid, then no syscalls, yield or waits. Verify distinct
    # cookies in data, stack, GPRs, XMM and the x87 stack on every loop.
    mov rbx, 0x8000001000
    cmp qword ptr [rbx], 0
    jne .Lbad
    movq rcx, xmm15
    or rcx, r12
    jnz .Lbad
    mov eax, 3
    int 0x80
    mov r13, rax
    mov [rbx], rax
    push rax
    movq xmm15, rax
    fild dword ptr [rbx]
    mov r14, rax
    not r14
    xor r12d, r12d
.Lbusy:
    inc r12
    # Exercise arithmetic flags across interrupts as well as saved GPRs.
    stc
    jnc .Lbad
    mov [rbx + 8], r12
    cmp r13, [rbx]
    jne .Lbad
    cmp r13, [rsp]
    jne .Lbad
    movq rcx, xmm15
    cmp r13, rcx
    jne .Lbad
    mov rdx, r14
    not rdx
    cmp r13, rdx
    jne .Lbad
    fist dword ptr [rbx + 16]
    cmp r13d, [rbx + 16]
    jne .Lbad
    test edi, edi
    je .Lbusy
    imul r11, r12, 7919
    rol r11, 13
    jmp .Lbusy
.Lbad:
    mov edi, 99
    jmp .Lexit

.Lperiodic:
    inc r12
    mov edi, 100
    mov eax, 2
    int 0x80
    jmp .Lperiodic
.Levent:
    mov eax, 7
    int 0x80
    mov edi, 17
    jmp .Lexit
.Lchild:
    mov edi, 40
    mov eax, 2
    int 0x80
.Lexit42:
    mov edi, 42
    jmp .Lexit
.Lparent:
    mov eax, 6
    int 0x80
    mov rdi, rax
    mov eax, 5
    int 0x80
    mov rdi, rax
    jmp .Lexit
.Lorphan:
    mov eax, 6
    int 0x80
    mov edi, 7
    jmp .Lexit
.Lhello:
    lea rsi, [rip + .Lmessage]
.Lput:
    movzx edi, byte ptr [rsi]
    test edi, edi
    je .Lexit
    inc rsi
    mov eax, 4
    int 0x80
    jmp .Lput
.Lmessage:
    .asciz "Hello from Ring 3!\n"
.Lexit:
    mov eax, 1
    int 0x80
    ud2
.Lkernel:
    mov rax, [0x100000]
    jmp .Lbad
.Lguard:
    sub rsp, 8192
    push rax
    jmp .Lbad
.Lcode:
    mov byte ptr [rip + apps_start], 0
    jmp .Lbad
.Lillegal:
    ud2
.Lport:
    in al, 0x60
    jmp .Lbad
.Lcr3:
    mov rax, cr3
    jmp .Lbad
.Lvga:
    mov byte ptr [0xb8000], 0
    jmp .Lbad
.Lnx:
    mov byte ptr [rsp-16], 0xc3
    lea rax, [rsp-16]
    call rax
    jmp .Lbad
.Ldivide:
    xor ecx, ecx
    div ecx
    jmp .Lbad
.Lreader:
    # One request per tick, returning the number of bytes verified by RustFS.
    mov eax, 8
    int 0x80
    test rax, rax
    js .Lbad
    jz .Ldone
    add r12, rax
    mov edi, 10
    mov eax, 2
    int 0x80
    jmp .Lreader
.Ldone:
    xor edi, edi
    jmp .Lexit
apps_end:
.popsection
