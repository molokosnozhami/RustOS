.intel_syntax noprefix
.code16
.section .text
.global _start

_start:
    cli
    cld
    xor ax, ax
    mov ds, ax
    mov es, ax
    mov ss, ax
    mov sp, 0x7c00
    mov [boot_drive], dl
    # Do not place early page tables over EBDA on a small BIOS base area.
    int 0x12
    cmp ax, 600
    jb low_memory

    # Load only the second-stage RustFS reader at physical 0x10000.
    # SeaBIOS UHCI: avoid reusing transfer descriptors within a Live
    # read. Other profiles still load all LOADER_SECTORS at once.
    mov si, offset disk_address_packet
    test byte ptr [0x7dfd], 0x80
    jz load_batch
    mov byte ptr [si+2], 1
load_batch:
    mov dl, [boot_drive]
    push word ptr [si+2]
    push si
    mov ah, 0x42
    int 0x13
    pop si
    pop cx
    jc disk_error
    cmp [si+2], cx
    jne disk_error
    add [si+8], cx
    add word ptr [si+4], 512
    cmp byte ptr [si+8], LOADER_SECTORS
    jbe load_batch

    # Check all words before executing the second stage, including padding.
    mov ax, 0x1000
    mov ds, ax
    xor si, si
    mov cx, LOADER_SECTORS * 256
    xor dx, dx
    cld
checksum:
    lodsw
    add dx, ax
    loop checksum
    xor ax, ax
    mov ds, ax
    cmp dx, LOADER_SUM
    jne disk_error

    # BIOS E820: up to 128 20-byte descriptors at 0x5000. Pass count in EDI.
    xor ebx, ebx
    xor bp, bp
    mov di, 0x5000
memory_map:
    mov edx, 0x534d4150
    mov eax, 0xe820
    mov ecx, 20
    int 0x15
    jc map_failed
    cmp eax, 0x534d4150
    jne map_failed
    cmp ecx, 20
    jb map_failed
    inc bp
    add di, 20
    test ebx, ebx
    jz map_done
    cmp bp, 128
    jb memory_map
map_failed:
    xor bp, bp
map_done:
    push bp
    mov dl, [boot_drive]
    lcall 0x1000, 16
    pop bp
    cli
    cld
    # Enable the A20 line through the fast gate exposed by the chipset.
    in al, 0x92
    or al, 0x02
    and al, 0xfe
    out 0x92, al

    lgdt [gdt_descriptor]
    mov eax, cr0
    or eax, 0x1
    mov cr0, eax
    ljmp 0x08, protected_mode

low_memory:
    mov si, offset memory_error_message
    jmp report
disk_error:
    mov si, offset disk_error_message
report:
    mov dx, 0x3f8
    mov al, '!'
    out dx, al
    call print_string
    cli
1:
    hlt
    jmp 1b

print_string:
    lodsb
    test al, al
    jz 2f
    mov ah, 0x0e
    mov bx, 0x0007
    int 0x10
    jmp print_string
2:
    ret

.code32
protected_mode:
    mov ax, 0x10
    mov ds, ax
    mov es, ax
    mov ss, ax
    mov esp, 0x80000

    # PML4 -> PDPT -> four page directories with 2 MiB identity pages.
    # The full 4 GiB identity map keeps PCI MMIO BARs such as AHCI visible.
    xor eax, eax
    mov edi, 0x90000
    mov ecx, 0x2000 / 4
    rep stosd
    mov dword ptr [0x90000], 0x91003
    mov edi, 0x91000
    mov eax, 0x92003
    mov ecx, 4
pdpt_entry:
    mov [edi], eax
    add edi, 8
    add eax, 0x1000
    loop pdpt_entry

    mov edi, 0x92000
    xor ebx, ebx
    mov ecx, 2048
4:
    mov eax, ebx
    or eax, 0x00000083
    mov dword ptr [edi], eax
    mov dword ptr [edi + 4], 0
    add ebx, 0x200000
    add edi, 8
    loop 4b

    mov eax, 0x90000
    mov cr3, eax
    mov eax, cr4
    # PAE plus OS support for SSE/SSE2 instructions used by compiled code.
    or eax, 0x620
    mov cr4, eax

    mov ecx, 0xc0000080
    rdmsr
    or eax, 0x100
    wrmsr

    mov eax, cr0
    or eax, 0x80000000
    mov cr0, eax
    ljmp 0x18, long_mode

.code64
long_mode:
    mov ax, 0x10
    mov ds, ax
    mov es, ax
    mov ss, ax
    # Stage 2 enters Rust via a call on this aligned stack.
    mov esp, 0x80000
    movzx edi, bp
    mov eax, 0x10000
    jmp rax

.align 8
gdt:
    .quad 0x0000000000000000
    .quad 0x00cf9a000000ffff # 32-bit code
    .quad 0x00cf92000000ffff # data
    .quad 0x00af9a000000ffff # 64-bit code
gdt_descriptor:
    .word gdt_descriptor - gdt - 1
    .long gdt

.align 4
disk_address_packet:
    .byte 0x10
    .byte 0
    .word LOADER_SECTORS
    .word 0x0000
    .word 0x1000
    .quad 1

boot_drive:
    .byte 0
disk_error_message:
    .asciz "Read/check"
memory_error_message:
    .asciz "RAM<600K"
    .org 509
    .byte 0
