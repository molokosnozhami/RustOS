OUTPUT_FORMAT(elf32-i386)
OUTPUT_ARCH(i386)
ENTRY(_start)

SECTIONS
{
    /DISCARD/ : { *(.note*) }
    . = 0x7c00;
    .text :
    {
        *(.text)
    }

    . = 0x7dfe;
    .signature :
    {
        SHORT(0xaa55)
    }
}

