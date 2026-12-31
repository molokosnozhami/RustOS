.section .text.entry,"ax"
    .code16
# DL saved at 5e01, BP = count of packed E820 records. The BIOS sees
# only low-memory buffers; INT 15/87 copies each batch above 1 MiB.
live_boot:
    mov [0x5e02], bp
    mov eax, [0x46c]
    mov [0x5e08], eax
    mov al, [0x7dfd]
    and al, 0x7f
    jnz live_choice
    # Mode 0: timed menu. The image can also specify a non-interactive mode.
    mov si, offset live_prompt - 0x10000
live_print:
    lodsb al, cs:[si]
    test al, al
    jz live_key
    mov ah, 0x0e
    mov bx, 7
    int 0x10
    jmp live_print
live_key:
    mov ah, 1
    int 0x16
    jz live_timeout
    xor ah, ah
    int 0x16
    sub al, '0'
    cmp al, 1
    jb live_key
    cmp al, 3
    ja live_key
    jmp live_choice
live_timeout:
    mov eax, [0x46c]
    sub eax, [0x5e08]
    cmp eax, 73
    jb live_key
    mov al, 1
live_choice:
    mov [0x5e00], al
    cmp al, 1
    je 1f
    xor al, al
1:  mov [0x7dfd], al
    mov byte ptr [0x5e26], 'H'
    mov word ptr [0x5e10], 16
    mov word ptr [0x5e12], 1
    mov dword ptr [0x5e14], 0x5c00
    mov dword ptr [0x5e18], 128
    mov dword ptr [0x5e1c], 0
    mov si, 0x5e10
    mov dl, [0x5e01]
    mov ah, 0x42
    int 0x13
    jc live_error
    cmp word ptr [0x5e12], 1
    jne live_error
    cmp dword ptr [0x5c00], 0x56494c52
    jne live_error
    cmp dword ptr [0x5c04], 0x31304545
    jne live_error
    mov eax, [0x5c08]
    test eax, eax
    jz live_error
    test eax, 7
    jnz live_error
    cmp eax, 0x3fffff
    ja live_error
    mov [0x5e0c], eax
    shl eax, 9
    mov byte ptr [0x5e26], 'M'
    # Take the top of a usable low E820 range which covers the kernel.
    mov cx, [0x5e02]
    jcxz live_no_ram
    mov si, 0x5000
live_range:
    cmp dword ptr [si+16], 1
    jne live_next
    cmp dword ptr [si+4], 0
    jne live_next
    cmp dword ptr [si], 0x100000
    ja live_next
    mov edx, 0x80000000
    cmp dword ptr [si+12], 0
    jne live_top
    mov edx, [si+8]
    add edx, [si]
    jc live_cap
    cmp edx, 0x80000000
    jbe live_top
live_cap:
    mov edx, 0x80000000
live_top:
    and edx, -4096
    mov edi, edx
    sub edx, eax
    jc live_next
    cmp edx, 0x200000
    jae live_check
live_next:
    add si, 20
    loop live_range
live_no_ram:
    jmp live_error
live_check:
    # Exclude reserved overlaps before the first high-memory write.
    mov cx, [0x5e02]
    mov si, 0x5000
2:  cmp dword ptr [si+16], 1
    je 3f
    cmp dword ptr [si+4], 0
    jne 3f
    mov eax, [si]
    cmp eax, edi
    jae 3f
    cmp dword ptr [si+12], 0
    jne live_error
    add eax, [si+8]
    jc live_error
    cmp eax, edx
    ja live_error
3:  add si, 20
    loop 2b
    mov [0x5e04], edx
    mov [0x5e20], edx
    mov dword ptr [0x5e18], 129
live_batch:
    # SeaBIOS UHCI has 16 transfer descriptors per list; a full-speed
    # bulk packet holds 64 bytes. Don't wrap that list during one EDD
    # transfer. An incomplete read remains fatal, never retry a stale BOT.
    mov byte ptr [0x5e26], 'R'
    mov eax, [0x5e0c]
    cmp eax, 2
    jbe 4f
    mov eax, 2
4:  mov [0x5e24], ax
    mov [0x5e12], ax
    mov dword ptr [0x5e14], 0x20000000
    mov si, 0x5e10
    mov dl, [0x5e01]
    mov ah, 0x42
    int 0x13
    jc live_error
    movzx ecx, word ptr [0x5e24]
    cmp cx, [0x5e12]
    jne live_error
    sub [0x5e0c], ecx
    add [0x5e18], ecx
    shl ecx, 8
    mov eax, [0x5e20]
    mov word ptr [0x5e52], ax
    shr eax, 16
    mov [0x5e54], al
    mov [0x5e57], ah
    mov word ptr [0x5e50], 0xffff
    mov word ptr [0x5e55], 0x0093
    mov dword ptr [0x5e48], 0xffff
    mov dword ptr [0x5e4c], 0x00009302
    mov si, 0x5e38
    xor ax, ax
    mov es, ax
    mov byte ptr [0x5e26], 'C'
    mov ax, 0x8700
    int 0x15
    jc live_error
    movzx eax, word ptr [0x5e24]
    shl eax, 9
    add [0x5e20], eax
    cmp dword ptr [0x5e0c], 0
    jne live_batch
    mov eax, [0x46c]
    sub eax, [0x5e08]
    mov [0x5e08], eax
    xor ax, ax
    mov es, ax
    cld
    jmp video_start
live_error:
    mov dx, 0x3f8
    mov al, '!'
    out dx, al
    # Before Serial.init: do not hang on a machine without a UART.
    mov dx, 0x3fd
    mov cx, 4096
7:  in al, dx
    test al, 0x20
    loopz 7b
    mov dx, 0x3f8
    mov al, [0x5e26]
    out dx, al
    mov si, offset live_failed - 0x10000
5:  lodsb al, cs:[si]
    test al, al
    jz 6f
    mov ah, 0x0e
    mov bx, 7
    int 0x10
    jmp 5b
6:  cli
    hlt
    jmp 6b
live_prompt:
    .asciz "RustOS Live (RAM only): 1 Desktop [default]  2 Text  3 Diagnostics\r\n"
live_failed:
    .asciz "Live: BIOS read, header or E820/copy failed"
    .code64
