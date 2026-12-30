//! Early serial output and x86 I/O shared by the loader and the kernel.
use core::arch::asm;
pub(crate) const COM1: u16 = 0x3f8;

pub(crate) struct Serial;
impl core::fmt::Write for Serial {
    fn write_str(&mut self, s: &str) -> core::fmt::Result {
        Serial::write_str(self, s);
        Ok(())
    }
}

impl Serial {
    pub(crate) fn init(&self) {
        unsafe {
            outb(COM1 + 1, 0x00); // Disable interrupts.
            outb(COM1 + 3, 0x80); // Enable divisor latch.
            outb(COM1, 0x03); // 38400 baud divisor.
            outb(COM1 + 1, 0x00);
            outb(COM1 + 3, 0x03); // 8 data bits, no parity, one stop bit.
            outb(COM1 + 2, 0xc7); // Enable FIFO and clear it.
            outb(COM1 + 4, 0x0b); // IRQs enabled, RTS/DSR set.
        }
    }

    pub(crate) fn write_byte(&self, byte: u8) {
        unsafe {
            while inb(COM1 + 5) & 0x20 == 0 {}
            outb(COM1, byte);
        }
    }

    pub(crate) fn write_str(&self, text: &str) {
        for byte in text.bytes() {
            self.write_byte(byte);
        }
    }

    pub(crate) fn write_hex_byte(&self, value: u8) {
        const HEX: &[u8; 16] = b"0123456789abcdef";
        self.write_byte(HEX[(value >> 4) as usize]);
        self.write_byte(HEX[(value & 0x0f) as usize]);
    }

    pub(crate) fn read_byte(&self) -> Option<u8> {
        unsafe {
            let status = inb(COM1 + 5);
            (status != 0xff && status & 1 != 0).then(|| inb(COM1))
        }
    }
}

pub(crate) unsafe fn outb(port: u16, value: u8) {
    asm!("out dx, al", in("dx") port, in("al") value, options(nomem, nostack, preserves_flags));
}

pub(crate) unsafe fn inb(port: u16) -> u8 {
    let value: u8;
    asm!("in al, dx", in("dx") port, out("al") value, options(nomem, nostack, preserves_flags));
    value
}

pub(crate) unsafe fn outl(port: u16, value: u32) {
    asm!("out dx, eax", in("dx") port, in("eax") value, options(nomem, nostack, preserves_flags));
}

pub(crate) unsafe fn inl(port: u16) -> u32 {
    let value: u32;
    asm!("in eax, dx", in("dx") port, out("eax") value, options(nomem, nostack, preserves_flags));
    value
}

pub(crate) unsafe fn inw(port: u16) -> u16 {
    let value: u16;
    asm!("in ax, dx", in("dx") port, out("ax") value, options(nomem, nostack, preserves_flags));
    value
}

pub(crate) unsafe fn outw(port: u16, value: u16) {
    asm!("out dx, ax", in("dx") port, in("ax") value, options(nomem, nostack, preserves_flags));
}
