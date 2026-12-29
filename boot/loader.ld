OUTPUT_FORMAT(elf64-x86-64)
ENTRY(_start)
SECTIONS {
    . = 0x10000;
    .text : { KEEP(*(.text.entry)) *(.text .text.*) }
    .rodata : { *(.rodata .rodata.*) *(.got .got.*) }
    .data : { *(.data .data.*) }
    ASSERT(_start == 0x10000, "stage 2 entry moved")
    ASSERT(. <= 0x10000 + 127 * 512, "stage 2 overlaps RustFS")
    __bss_start = .;
    .bss (NOLOAD) : { *(COMMON) *(.bss .bss.*) }
    __bss_end = .;
    ASSERT(. <= 0x4f000, "stage 2 workspace overlaps stack")
    /DISCARD/ : { *(.eh_frame*) *(.comment*) *(.note*) }
}
