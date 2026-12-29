OUTPUT_FORMAT(elf64-x86-64)
OUTPUT_ARCH(i386:x86-64)
ENTRY(kmain)

PHDRS
{
    code PT_LOAD FLAGS(5);
    ro PT_LOAD FLAGS(4);
    rw PT_LOAD FLAGS(6);
}

SECTIONS
{
    . = 0x100000;
    __text = .;
    .text : { KEEP(*(.text.entry)) *(.text .text.*) } :code
    . = ALIGN(4096);
    __rodata = .;
    .rodata : { *(.rodata .rodata.*) *(.got .got.*) } :ro
    . = ALIGN(4096);
    __data = .;
    .data : { *(.data .data.*) } :rw
    .bss (NOLOAD) : { *(COMMON) *(.bss .bss.*) } :rw
    . = ALIGN(4096);
    __end = .;
    ASSERT(kmain == 0x100000, "entry moved")
    ASSERT(. <= 0x80000000, "kernel exceeds the static small code model")
    /DISCARD/ : { *(.eh_frame*) *(.comment*) *(.note*) }
}
