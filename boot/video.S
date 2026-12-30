    .section .text.entry,"ax"
    .code16
# Called after checksum and E820, before PE. DS=ES=0.
# 6000: signature, 6100: selected mode, 6200: controller.
video_boot:
    mov byte ptr [0x5e01], dl
    mov byte ptr [0x5e00], 0
    mov dword ptr [0x5e30], 0
    cmp byte ptr [0x7dfd], 64
    je installed_menu
    test byte ptr [0x7dfd], 0x80
    jnz live_boot
video_start:
    mov word ptr [0x6000], 0
    mov al, [0x7dfd]
    cmp al, 1
    jb video_done
    cmp al, 4
    ja video_done
    mov word ptr [0x6000], 1
    # Copy ROM ASCII glyphs for the console before leaving mode 3.
    mov ax, 0x1130
    mov bh, 6
    int 0x10
    push ds
    push es
    pop ds
    mov si, bp
    mov ax, 0x400
    mov es, ax
    xor di, di
    mov cx, 1024
    cld
    rep movsw
    pop ds
    push ds
    pop es
    mov di, 0x6200
    mov dword ptr [di], 0x32454256
    mov ax, 0x4f00
    int 0x10
    cmp ax, 0x4f
    jne video_done
    cmp word ptr [0x6204], 0x200
    jb video_done
    mov dl, [0x7dfd]
    dec dl
    mov dh, 4
v_try:
    lds si, dword ptr [0x620e]
    mov bp, 512
v_next:
    cld
    lodsw
    cmp ax, 0xffff
    je v_again
    mov cx, ax
    pusha
    push ds
    push es
    pop ds
    mov di, 0x6100
    mov ax, 0x4f01
    int 0x10
    pop ds
    cmp ax, 0x4f
    popa
    jne v_skip
    mov ax, es:[0x6100]
    and ax, 0x99
    cmp ax, 0x99
    jne v_skip
    cmp byte ptr es:[0x611b], 6
    jne v_skip
    cmp dword ptr es:[0x6128], 0x100000
    jb v_skip
    mov eax, 0x03000400
    test dl, 1
    jz 1f
    mov eax, 0x02580320
1:  cmp es:[0x6112], eax
    jne v_skip
    mov bx, 0x611f
    mov di, 0x6110
    cmp word ptr es:[0x6204], 0x300
    jb 2f
    mov bx, 0x6136
    mov di, 0x6132
2:  mov ax, es:[di]
    mov es:[0x6100+16], ax
    cmp ax, 8192
    ja v_skip
    mov ax, es:[0x6112]
    add ax, ax
    test dl, 2
    jnz v_rgb
    add ax, ax
    cmp byte ptr es:[0x6119], 32
    jne v_skip
    cmp dword ptr es:[bx], 0x08081008
    jne v_skip
    cmp word ptr es:[bx+4], 8
    jne v_skip
    jmp v_select
v_rgb:
    cmp byte ptr es:[0x6119], 16
    jne v_skip
    cmp dword ptr es:[bx], 0x05060b05
    jne v_skip
    cmp word ptr es:[bx+4], 5
    jne v_skip
v_select:
    cmp es:[di], ax
    jb v_skip
    pusha
    mov bx, cx
    or bx, 0x4000
    mov ax, 0x4f02
    int 0x10
    cmp ax, 0x4f
    popa
    jne v_skip
    mov word ptr es:[0x6000], 0x5642
    jmp video_done
v_skip:
    dec bp
    jnz v_next
v_again:
    push es
    pop ds
    xor dl, 2
    cmp dh, 3
    jne 3f
    xor dl, 1
3:  dec dh
    jnz v_try
    mov ax, 3
    int 0x10
video_done:
    xor ax, ax
    mov ds, ax
    mov es, ax
    .byte 0xcb # retf with 16-bit return IP (LLVM defaults to retfd)
    .code64
