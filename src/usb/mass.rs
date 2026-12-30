//! USB Mass Storage, SCSI transparent, Bulk-Only Transport. No write CDB.
use super::host::{Host, Pipe, BYTES};
use crate::fs::{Blocks, Result, Sector};

#[derive(Default, Clone, Copy)]
pub struct Unit {
    pub input: Pipe,
    pub output: Pipe,
    pub count: u64,
    pub sector: u32,
    pub removable: bool,
    pub model: [u8; 24],
    tag: u32,
}
impl Unit {
    fn command(&mut self, h: &mut Host, p: usize, cdb: &[u8], data: &mut [u8]) -> Result<()> {
        self.tag = self.tag.wrapping_add(1);
        let mut cbw = [0u8; 31];
        cbw[..4].copy_from_slice(b"USBC");
        cbw[4..8].copy_from_slice(&self.tag.to_le_bytes());
        cbw[8..12].copy_from_slice(&(data.len() as u32).to_le_bytes());
        cbw[12] = 128;
        cbw[14] = cdb.len() as u8;
        cbw[15..15 + cdb.len()].copy_from_slice(cdb);
        if h.bulk(p, &mut self.output, &mut cbw)? != 31 {
            return Err("short USB CBW");
        }
        let n = if data.is_empty() {
            0
        } else {
            h.bulk(p, &mut self.input, data)?
        };
        let mut status = [0; 13];
        let read = h.bulk(p, &mut self.input, &mut status)?;
        super::protocol::csw(&status[..read], self.tag, data.len(), n)
    }
    pub fn identify(&mut self, h: &mut Host, p: usize) -> Result<()> {
        let mut info = [0; 36];
        self.command(h, p, &[0x12, 0, 0, 0, 36, 0], &mut info)?;
        self.removable = info[1] & 128 != 0;
        self.model.copy_from_slice(&info[8..32]);
        for _ in 0..3 {
            match self.command(h, p, &[0; 6], &mut []) {
                Ok(()) => break,
                Err("SCSI check condition") => {
                    self.command(h, p, &[3, 0, 0, 0, 18, 0], &mut [0; 18])?;
                    super::host::delay(2)
                }
                Err(e) => return Err(e),
            }
        }
        let mut capacity = [0; 8];
        self.command(h, p, &[0x25, 0, 0, 0, 0, 0, 0, 0, 0, 0], &mut capacity)?;
        self.sector = u32::from_be_bytes(capacity[4..].try_into().unwrap());
        self.count = u32::from_be_bytes(capacity[..4].try_into().unwrap()) as u64 + 1;
        if self.sector != 512 {
            return Err("USB logical sector is not 512");
        }
        if self.count == 1 << 32 {
            return Err("READ CAPACITY(16) required");
        }
        Ok(())
    }
    pub fn read(&mut self, h: &mut Host, p: usize, lba: u64, data: &mut [u8]) -> Result<()> {
        let n = data.len() / 512;
        if data.is_empty()
            || !data.len().is_multiple_of(512)
            || data.len() > BYTES
            || lba >= self.count
            || n as u64 > self.count - lba
        {
            return Err("USB read bounds");
        }
        let mut cdb = [0; 10];
        cdb[0] = 0x28;
        cdb[2..6].copy_from_slice(&(lba as u32).to_be_bytes());
        cdb[7..9].copy_from_slice(&(n as u16).to_be_bytes());
        self.command(h, p, &cdb, data)
    }
}

pub struct ReadOnly<'a> {
    pub h: &'a mut Host,
    pub unit: &'a mut Unit,
    pub port: usize,
    pub base: u64,
    pub sectors: u64,
    pub cache: &'a mut [u8],
    pub first: u64,
    pub reads: u64,
}
impl Blocks for &mut ReadOnly<'_> {
    fn capacity(&self) -> u64 {
        self.sectors
    }
    fn read(&mut self, lba: u64, sector: &mut Sector) -> Result<()> {
        if lba >= self.sectors {
            return Err("USB volume bounds");
        }
        if self.h.changed() {
            return Err("USB unplugged; request cancelled");
        }
        let n = self.cache.len() as u64 / 512;
        if lba < self.first || lba - self.first >= n {
            let bytes = (self.sectors - lba).min(n) as usize * 512;
            self.first = u64::MAX;
            self.unit
                .read(self.h, self.port, self.base + lba, &mut self.cache[..bytes])?;
            self.first = lba;
            self.reads += 1;
        }
        let pos = (lba - self.first) as usize * 512;
        sector.copy_from_slice(&self.cache[pos..pos + 512]);
        Ok(())
    }
    fn write(&mut self, _: u64, _: &Sector) -> Result<()> {
        Err("USB is read-only")
    }
    fn flush(&mut self) -> Result<()> {
        Ok(())
    }
}
