# Physical 9000h, copied once while BIOS identity mappings still exist.
# a000: kernel CR3, EFER mask, stack top, entry, GDTR.
.section .rodata
.balign 16
.code16
.global ap_start,ap_end
ap_start:
    cli
    cld
    xor ax,ax
    mov ds,ax
    lgdt [0xa018]
    mov eax,0x620
    mov cr4,eax
    mov eax,[0xa000]
    mov cr3,eax
    mov ecx,0xc0000080
    rdmsr
    or eax,[0xa004]
    wrmsr
    mov eax,0x80010023
    mov cr0,eax
    .byte 0x66,0xea
    .long 0x9000 + (ap_long - ap_start)
    .word 8
.code64
ap_long:
    mov ax,16
    mov ds,ax
    mov es,ax
    mov ss,ax
    fninit
    mov rsp,[0xa008]
    mov rax,[0xa010]
    call rax
    ud2
.balign 8
.global ap_gdt
ap_gdt:
    # Pre-set Accessed: GDT is mapped read-only.
    .quad 0,0x00af9b000000ffff,0x00cf93000000ffff
ap_end:
.text
.global ap_irq
ap_irq:
    iretq

# A delayed doorbell may arrive after the AP has already entered Ring 3.
.global ap_wake
ap_wake:
    push rax
    mov eax, 0xfee000b0
    mov dword ptr [rax], 0
    pop rax
    iretq
