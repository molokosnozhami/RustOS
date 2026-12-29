//! VGA mode 3, 80x25. Install the extra glyphs while the bootstrap
//! identity map still covers the font plane. Leave the BIOS ASCII intact.
use crate::{inb, outb};
pub(crate) const GLYPHS: [[u8; 7]; 33] = [
    [14, 17, 17, 31, 17, 17, 17],
    [31, 16, 16, 30, 17, 17, 30], // А Б
    [30, 17, 17, 30, 17, 17, 30],
    [31, 16, 16, 16, 16, 16, 16],
    [7, 9, 9, 9, 9, 31, 17],
    [31, 16, 16, 30, 16, 16, 31],
    [21, 21, 21, 14, 21, 21, 21],
    [14, 17, 1, 6, 1, 17, 14], // Ж З
    [17, 17, 19, 21, 25, 17, 17],
    [10, 4, 17, 19, 21, 25, 17],
    [17, 18, 20, 24, 20, 18, 17],
    [7, 9, 9, 9, 9, 9, 17],
    [17, 27, 21, 21, 17, 17, 17],
    [17, 17, 17, 31, 17, 17, 17], // М Н
    [14, 17, 17, 17, 17, 17, 14],
    [31, 17, 17, 17, 17, 17, 17],
    [30, 17, 17, 30, 16, 16, 16],
    [14, 17, 16, 16, 16, 17, 14],
    [31, 4, 4, 4, 4, 4, 4],
    [17, 17, 17, 15, 1, 17, 14],
    [4, 14, 21, 21, 21, 14, 4],
    [17, 17, 10, 4, 10, 17, 17], // Ф Х
    [18, 18, 18, 18, 18, 31, 1],
    [17, 17, 17, 15, 1, 1, 1],
    [21, 21, 21, 21, 21, 21, 31],
    [21, 21, 21, 21, 21, 31, 1],
    [24, 8, 8, 14, 9, 9, 14],
    [17, 17, 17, 29, 21, 21, 29], // Ъ Ы
    [16, 16, 16, 30, 17, 17, 30],
    [14, 17, 1, 15, 1, 17, 14],
    [18, 21, 21, 29, 21, 21, 18],
    [15, 17, 17, 15, 5, 9, 17],
    [10, 0, 31, 16, 30, 16, 31],
];

fn register(port: u16, index: u8, val: Option<u8>) -> u8 {
    unsafe {
        outb(port, index);
        if let Some(b) = val {
            outb(port + 1, b);
        }
        inb(port + 1)
    }
}
fn load_font() -> bool {
    let seq = 0x3c4;
    let gc = 0x3ce;
    if unsafe { inb(0x3cc) } & 1 == 0 || register(0x3d4, 9, None) & 31 != 15 {
        return false;
    }
    let regs = [(seq, 2, 4), (seq, 4, 6), (gc, 4, 2), (gc, 5, 0), (gc, 6, 4)];
    let saved = regs.map(|(port, idx, _)| register(port, idx, None));
    let mut ok = true;
    for (port, idx, val) in regs {
        register(port, idx, Some(val));
    }
    if ok {
        for i in 0..66 {
            let shape = GLYPHS[i % 33];
            for y in 0..16 {
                let row = if i < 33 { y - 1i32 } else { (y - 4) * 14 / 11 };
                let dots = if (0..14).contains(&row) {
                    shape[row as usize / 2] << 2
                } else {
                    0
                };
                let ptr = (0xa0000 + (128 + i) * 32 + y as usize) as *mut u8;
                // Plane 2, single byte stores, blank margins on both sides.
                unsafe {
                    ptr.write_volatile(dots);
                    ok &= ptr.read_volatile() == dots;
                }
            }
        }
    }
    for ((port, idx, _), val) in regs.into_iter().zip(saved) {
        register(port, idx, Some(val));
    }
    ok
}

pub(crate) struct VgaText {
    x: usize,
    y: usize,
    color: u8,
    cyrillic: bool,
    lead: u8,
    state: u8,
    args: [usize; 2],
    at: usize,
}
const SCREEN: *mut u16 = 0xb8000 as *mut u16;
impl VgaText {
    pub fn new() -> Self {
        Self {
            x: 0,
            y: 0,
            color: 7,
            cyrillic: crate::video::requested() || load_font(),
            lead: 0,
            state: 0,
            args: [0; 2],
            at: 0,
        }
    }
    fn put(&self, i: usize, b: u8) {
        debug_assert!(i < 2000);
        if crate::video::cell(i, b) {
            return;
        }
        unsafe {
            SCREEN
                .add(i)
                .write_volatile(u16::from_le_bytes([b, self.color]))
        }
    }
    fn erase(&self, start: usize, end: usize) {
        for i in start..end {
            self.put(i, b' ')
        }
    }
    pub fn clear(&mut self) {
        self.erase(0, 2000);
        self.x = 0;
        self.y = 0;
        self.cursor();
    }
    fn cursor(&self) {
        if crate::video::mode().is_some() {
            return;
        }
        let n = self.y * 80 + self.x.min(79);
        unsafe {
            outb(0x3d4, 14);
            outb(0x3d5, (n >> 8) as u8);
            outb(0x3d4, 15);
            outb(0x3d5, n as u8);
        }
    }
    fn newline(&mut self) {
        self.x = 0;
        if self.y < 24 {
            self.y += 1;
            return;
        }
        if crate::video::mode().is_some() {
            crate::video::scroll();
            self.erase(1920, 2000);
            return;
        }
        for i in 0..1920 {
            unsafe {
                SCREEN
                    .add(i)
                    .write_volatile(SCREEN.add(i + 80).read_volatile());
            }
        }
        self.erase(1920, 2000);
    }
    fn glyph(&mut self, b: u8) {
        if self.x == 80 {
            self.newline();
        }
        self.put(self.y * 80 + self.x, b);
        self.x += 1;
    }
    fn csi(&mut self, b: u8) {
        let n = self.args[0];
        let k = n.max(1);
        let cursor = self.y * 80 + self.x;
        match b {
            b'A' => self.y = self.y.saturating_sub(k),
            b'B' => self.y = (self.y + k).min(24),
            b'C' => self.x = (self.x + k).min(79),
            b'D' => self.x = self.x.saturating_sub(k),
            b'H' | b'f' => {
                self.x = self.args[1].saturating_sub(1).min(79);
                self.y = (k - 1).min(24);
            }
            b'J' if n == 2 => self.clear(),
            b'J' => self.erase(cursor, 2000),
            b'K' => self.erase(cursor, self.y * 80 + 80),
            b'm' => {
                self.color = match n {
                    7 => 0x70,
                    96 => 11,
                    _ => 7,
                }
            }
            b'l' | b'h' if n == 25 && crate::video::mode().is_none() => {
                register(0x3d4, 10, Some(if b == b'h' { 14 } else { 46 }));
            }
            _ => (),
        }
    }
    fn feed(&mut self, b: u8) {
        if b == 27 {
            self.state = 1;
            self.lead = 0;
            return;
        }
        if self.state == 1 {
            self.state = if b == b'[' { 2 } else { 0 };
            self.args = [0; 2];
            self.at = 0;
            return;
        }
        if self.state == 2 {
            match b {
                b'0'..=b'9' => {
                    self.args[self.at] = (self.args[self.at] * 10 + usize::from(b - b'0')).min(999)
                }
                b';' => self.at = 1,
                b'?' => (),
                _ => {
                    self.state = 0;
                    self.csi(b);
                }
            }
            return;
        }
        let lead = core::mem::take(&mut self.lead);
        match b {
            13 => self.x = 0,
            10 => self.newline(),
            8 => self.x = self.x.saturating_sub(1),
            9 => {
                for _ in 0..8 - self.x % 8 {
                    self.glyph(b' ')
                }
            }
            32..=126 => self.glyph(b),
            0xd0 | 0xd1 => self.lead = b,
            128..=191 if lead != 0 => {
                let code = 64 * (lead as u16 & 31) + (b & 63) as u16;
                let index = match code {
                    0x410..=0x42f => code - 0x410,
                    0x430..=0x44f => code - 0x430 + 33,
                    0x401 => 32,
                    0x451 => 65,
                    _ => {
                        self.glyph(b'?');
                        return;
                    }
                };
                let ascii = b"ABVGDEJZIIKLMNOPRSTUFHC4WW'Y'EUAE";
                self.glyph(if self.cyrillic {
                    128 + index as u8
                } else {
                    ascii[(index % 33) as usize]
                });
            }
            192..=255 => self.glyph(b'?'),
            _ => (),
        }
    }
    pub fn write_byte(&mut self, b: u8) {
        self.feed(b);
        self.cursor();
    }
    pub fn write_str(&mut self, s: &str) {
        for b in s.bytes() {
            self.feed(b);
        }
        self.cursor();
    }
    pub fn backspace(&mut self) {
        if self.x == 0 && self.y > 0 {
            self.y -= 1;
            self.x = 80;
        }
        self.x = self.x.saturating_sub(1);
        self.put(self.y * 80 + self.x, b' ');
        self.cursor();
    }
}
