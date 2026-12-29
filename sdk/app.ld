ENTRY(_start)
PHDRS {
    code PT_LOAD FILEHDR PHDRS FLAGS(5);
    ro PT_LOAD FLAGS(4);
    data PT_LOAD FLAGS(6);
    stack PT_GNU_STACK FLAGS(6);
}
SECTIONS {
    . = 0x8000000000 + SIZEOF_HEADERS;
    .text : { KEEP(*(.text.start)) *(.text .text.* .ltext .ltext.*) } :code
    . = ALIGN(4096);
    .rodata : { *(.rodata .rodata.* .lrodata .lrodata.*) } :ro
    . = ALIGN(4096);
    .data : { *(.data .data.* .ldata .ldata.* .got .got.*) } :data
    .bss (NOLOAD) : { *(.bss .bss.* .lbss .lbss.* COMMON) } :data
    /DISCARD/ : { *(.eh_frame* .comment .note.*) }
}
