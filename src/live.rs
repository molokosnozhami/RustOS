//! Read-only BIOS handoff in low memory. All multi-byte fields are LE.
use crate::fs::{self, Blocks, Result, Sector};

pub fn mode() -> u8 {
    unsafe { (0x5e00 as *const u8).read_volatile() }
}
pub fn bios_drive() -> u8 {
    unsafe { (0x5e01 as *const u8).read_volatile() }
}
pub fn bios_ticks() -> u32 {
    unsafe { (0x5e08 as *const u32).read_volatile() }
}
pub fn header() -> &'static Sector {
    unsafe { &*(0x5c00 as *const Sector) }
}
pub fn word(offset: usize) -> u32 {
    u32::from_le_bytes(header()[offset..offset + 4].try_into().unwrap())
}
pub struct Seed {
    pub start: usize,
    pub len: usize,
}
impl Seed {
    pub fn from_bios() -> Result<Self> {
        let start = unsafe { (0x5e04 as *const u32).read_volatile() } as usize;
        let len = word(8) as usize * 512;
        if !(1..=3).contains(&mode())
            || &header()[..8] != b"RLIVEE01"
            || fs::crc(&header()[..508]) != word(508)
            || start < 0x200000
            || !start.is_multiple_of(4096)
            || !len.is_multiple_of(4096)
            || len < 512 * 181
            || start + len > 0x80000000
            || word(12) < word(8)
        {
            return Err("invalid Live handoff");
        }
        Ok(Self { start, len })
    }
    #[cfg(loader)]
    pub fn check(&self) -> Result<()> {
        let bytes = unsafe { core::slice::from_raw_parts(self.start as *const u8, self.len) };
        if fs::crc(bytes) != word(16) {
            return Err("Live seed CRC");
        }
        Ok(())
    }
}
impl Blocks for Seed {
    fn capacity(&self) -> u64 {
        word(12) as u64
    }
    fn read(&mut self, lba: u64, data: &mut Sector) -> Result<()> {
        if !(fs::VOLUME..self.capacity()).contains(&lba) || (!cfg!(loader) && mode() == 3) {
            return Err("Live LBA");
        }
        let at = lba as usize * 512;
        if at < self.len {
            *data = unsafe { *((self.start + at) as *const Sector) };
        } else {
            data.fill(0)
        }
        Ok(())
    }
    fn write(&mut self, _: u64, _: &Sector) -> Result<()> {
        Err("immutable Live seed")
    }
    fn flush(&mut self) -> Result<()> {
        Ok(())
    }
}
