    .section .text.entry,"ax"
    .code16
installed_menu:
    mov byte ptr [0x5e30], 1
    mov si, offset installed_prompt - 0x10000
1:  lodsb al, cs:[si]
    test al, al
    jz 2f
    mov dx, 0x3f8
    out dx, al
    mov ah, 14
    mov bx, 7
    int 0x10
    jmp 1b
2:  mov edi, [0x46c]
3:  mov dx, 0x3fd
    in al, dx
    cmp al, 255
    je 4f
    test al, 1
    jz 4f
    mov dx, 0x3f8
    in al, dx
    jmp 5f
4:  mov ah, 1
    int 0x16
    jz 6f
    xor ah, ah
    int 0x16
5:  sub al, '0'
    cmp al, 1
    jb 6f
    cmp al, 4
    jbe 7f
6:  mov eax, [0x46c]
    sub eax, edi
    cmp eax, 46
    jb 3b
    mov al, 1
7:  mov [0x5e32], al
    cmp al, 4
    sete byte ptr [0x7dfd]
    jmp video_start
installed_prompt:
    .asciz "RustOS AB: 1 Current/text  2 Previous  3 Rescue  4 Desktop\r\n"
    .code64
