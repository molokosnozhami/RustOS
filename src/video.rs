//! Only the supervisor translates the BIOS framebuffer. Applications
//! publish checked XRGB rows, never raw MMIO or physical addresses.
use core::sync::atomic::{AtomicUsize, Ordering::Relaxed};
static BASE: AtomicUsize = AtomicUsize::new(0);
#[derive(Clone, Copy)]
pub struct Mode {
    pub w: usize,
    pub h: usize,
    pub pitch: usize,
    pub bpp: usize,
    base: usize,
}
fn u16at(a: usize) -> usize {
    unsafe { (a as *const u16).read_unaligned() as usize }
}
pub fn requested() -> bool {
    u16at(0x6000) == 0x5642
}
fn read() -> Mode {
    Mode {
        base: unsafe { (0x6128 as *const u32).read() as usize },
        w: u16at(0x6112),
        h: u16at(0x6114),
        pitch: u16at(0x6110),
        bpp: u16at(0x6119) & 255,
    }
}
pub fn mode() -> Option<Mode> {
    (BASE.load(Relaxed) != 0).then(read)
}
pub fn init() {
    if !requested() {
        if u16at(0x6000) == 1 {
            crate::Serial.write_str("VBE: no compatible mode, text console\r\n")
        }
        return;
    }
    let m = read();
    let bytes = m.pitch * m.h;
    if !matches!((m.w, m.h), (800, 600) | (1024, 768))
        || !matches!(m.bpp, 16 | 32)
        || m.pitch < m.w * m.bpp / 8
        || m.pitch > 8192
        || bytes > u16at(0x6212) * 65536
        || crate::memory::paging::map_device(m.base, bytes).is_err()
    {
        crate::Serial.write_str("VBE: invalid aperture, use COM1\r\n");
        return;
    }
    BASE.store(m.base, Relaxed);
    crate::Serial.write_str("VBE ready\r\n");
}
impl Mode {
    pub fn centered(self) -> Self {
        Self {
            w: 800,
            h: 600,
            base: self.base + (self.h - 600) / 2 * self.pitch + (self.w - 800) / 2 * (self.bpp / 8),
            ..self
        }
    }
    pub fn row(&self, x: usize, y: usize, src: &[u32]) {
        assert!(y < self.h && x + src.len() <= self.w);
        let p = self.base + y * self.pitch + x * self.bpp / 8;
        unsafe {
            if self.bpp == 32 {
                core::arch::asm!("cld","rep movsd", inout("rsi") src.as_ptr()=>_, inout("rdi") p=>_,inout("rcx") src.len()=>_,options(nostack));
            } else {
                for (i, &v) in src.iter().enumerate() {
                    (p as *mut u16).add(i).write_volatile(
                        (((v >> 8) & 0xf800) | ((v >> 5) & 0x7e0) | ((v >> 3) & 31)) as u16,
                    )
                }
            }
        }
    }
}
pub fn clear() {
    if let Some(m) = mode() {
        let row = [0; 1024];
        for y in 0..m.h {
            m.row(0, y, &row[..m.w]);
        }
    }
}
pub fn cell(i: usize, c: u8) -> bool {
    let Some(m) = mode() else { return false };
    for r in 0..16 {
        let bits = if c < 128 {
            unsafe { ((0x4000 + c as usize * 16 + r) as *const u8).read() }
        } else if c < 194 && r > 0 && r < 15 {
            crate::vga::GLYPHS[(c as usize - 128) % 33][(r - 1) / 2] << 2
        } else {
            0
        };
        let row: [u32; 8] =
            core::array::from_fn(|b| if bits & (128 >> b) != 0 { 0xc9d9e8 } else { 0 });
        m.row(i % 80 * 8, i / 80 * 16 + r, &row);
    }
    true
}
pub fn scroll() {
    if let Some(m) = mode() {
        for y in 0..384 {
            let dst = m.base + y * m.pitch;
            unsafe {
                core::arch::asm!("cld","rep movsd", inout("rsi") (dst+16*m.pitch)=>_,inout("rdi") dst=>_,inout("rcx") (640*m.bpp/32)=>_,options(nostack));
            }
        }
    }
}

use crate::{inb, outb};
pub static OWNER: core::sync::atomic::AtomicU32 = core::sync::atomic::AtomicU32::new(0);
pub fn active() -> bool {
    OWNER.load(Relaxed) != 0
}
// Enable the second i8042 port only during a session. Read ACKs with
// interrupts masked, leaving packet decoding to the desktop.
static PACKET: core::sync::atomic::AtomicUsize = core::sync::atomic::AtomicUsize::new(0);
pub fn packet_bytes() -> usize {
    PACKET.load(Relaxed)
}
pub fn mouse(on: bool) -> u64 {
    let ps2 = ps2_mouse(on);
    let len = if ps2 == 0 && on && crate::usb::ENABLED.load(Relaxed) {
        4
    } else {
        ps2
    };
    PACKET.store(len as usize, Relaxed);
    len
}
fn ps2_mouse(on: bool) -> u64 {
    fn wait(bit: u8, value: u8) -> bool {
        for _ in 0..20000 {
            let s = unsafe { inb(0x64) };
            if s == 255 {
                return false;
            }
            if s & bit == value {
                return true;
            }
        }
        false
    }
    fn send(b: u8) -> bool {
        unsafe {
            if !wait(2, 0) {
                return false;
            }
            outb(0x64, 0xd4);
            if !wait(2, 0) {
                return false;
            }
            outb(0x60, b);
            wait(33, 33) && inb(0x60) == 0xfa
        }
    }
    unsafe {
        core::arch::asm!("cli");
        let ret = (|| {
            if !wait(2, 0) {
                return 0;
            }
            outb(0x64, 0xa8);
            if !on {
                send(0xf5);
                if wait(2, 0) {
                    outb(0x64, 0xa7)
                }
                return 0;
            }
            if !send(0xf6) {
                return 0;
            }
            let mut bytes = 3;
            if [0xf3, 200, 0xf3, 100, 0xf3, 80, 0xf2].into_iter().all(send)
                && wait(33, 33)
                && inb(0x60) == 3
            {
                bytes = 4
            }
            if send(0xf4) {
                bytes
            } else {
                0
            }
        })();
        crate::idle::enable();
        ret
    }
}
