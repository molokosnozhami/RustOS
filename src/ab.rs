//! Dedicated raw disk v1. Shared by stage two, the kernel and image tools.
use crate::fs::{self, Blocks, Result, Sector, Volume};
pub const BASE: u64 = 130;
pub const MIN_DATA: u64 = 1024;
pub const INIT: u8 = 0;
pub const STABLE: u8 = 1;
pub const COPYING: u8 = 2;
pub const READY: u8 = 3;
pub const TRIAL: u8 = 4;
pub const TRIED: u8 = 5;
pub const BACK: u8 = 6;
pub const INVALID: &str = "invalid installation metadata";
pub const BAD: &str = "incompatible or damaged local kit";
const MAGIC: &[u8; 8] = b"RUSTAB01";
pub fn u32at(s: &Sector, i: usize) -> u32 {
    u32::from_le_bytes(s[i..i + 4].try_into().unwrap())
}
pub fn u64at(s: &Sector, i: usize) -> u64 {
    u64::from_le_bytes(s[i..i + 8].try_into().unwrap())
}
fn put(s: &mut Sector, i: usize, v: u64) {
    s[i..i + 8].copy_from_slice(&v.to_le_bytes())
}
pub fn read(d: &mut impl Blocks, l: u64) -> Result<Sector> {
    let mut s = [0; 512];
    d.read(l, &mut s)?;
    Ok(s)
}
pub fn persist(d: &mut impl Blocks, l: u64, s: &Sector) -> Result<()> {
    d.write(l, s)?;
    d.flush()?;
    if &read(d, l)? != s {
        return Err("write verification failed");
    }
    Ok(())
}
pub fn span(n: u64) -> u64 {
    (n + 1).next_power_of_two() * 2
}
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Record {
    pub seq: u64,
    pub id: u64,
    pub capacity: u64,
    pub span: u64,
    pub disk: u32,
    pub active: u8,
    pub phase: u8,
    pub valid: u8,
    pub reason: u8,
    pub kits: [u32; 2],
    pub boot: u32,
}
impl Record {
    pub fn start(&self, i: u8) -> u64 {
        BASE + self.span * i as u64
    }
    pub fn data(&self) -> u64 {
        self.start(2)
    }
    pub fn encode(&self) -> Sector {
        let mut s = [0; 512];
        s[..8].copy_from_slice(MAGIC);
        for (i, w) in [self.seq, self.id, self.capacity, self.span]
            .iter()
            .enumerate()
        {
            put(&mut s, 8 + i * 8, *w)
        }
        s[40..44].copy_from_slice(&[self.active, self.phase, self.valid, self.reason]);
        for (i, w) in [self.disk, self.kits[0], self.kits[1], self.boot]
            .iter()
            .enumerate()
        {
            s[44 + i * 4..48 + i * 4].copy_from_slice(&w.to_le_bytes())
        }
        fs::seal(&mut s);
        s
    }
    pub fn decode(s: &Sector, cap: u64) -> Option<Self> {
        let r = Self {
            seq: u64at(s, 8),
            id: u64at(s, 16),
            capacity: u64at(s, 24),
            span: u64at(s, 32),
            active: s[40],
            phase: s[41],
            valid: s[42],
            reason: s[43],
            disk: u32at(s, 44),
            kits: [u32at(s, 48), u32at(s, 52)],
            boot: u32at(s, 56),
        };
        if r.capacity != cap
            || r.id == 0
            || r.seq == 0
            || r.active > 1
            || r.phase > BACK
            || !(512..=1 << 34).contains(&r.span)
            || !r.span.is_power_of_two()
            || r.data() + MIN_DATA > cap
            || r.valid > 3
            || (r.phase != INIT && r.valid & (1 << r.active) == 0)
            || (r.phase == INIT && (r.valid != 0 || r.active != 0))
            || (matches!(r.phase, READY | TRIAL | TRIED) && r.valid != 3)
            || &r.encode() != s
        {
            return None;
        }
        Some(r)
    }
    pub fn load(d: &mut impl Blocks) -> Result<Self> {
        let a = Self::decode(&read(d, 128)?, d.capacity()).filter(|r| r.seq & 1 == 0);
        let b = Self::decode(&read(d, 129)?, d.capacity()).filter(|r| r.seq & 1 == 1);
        match (a, b) {
            (Some(x), Some(y))
                if x.id != y.id
                    || x.span != y.span
                    || x.disk != y.disk
                    || x.boot != y.boot
                    || (x.seq == y.seq && x != y) =>
            {
                Err("conflicting installation records")
            }
            (Some(x), Some(y)) => Ok(if x.seq >= y.seq { x } else { y }),
            (Some(x), None) | (None, Some(x)) => Ok(x),
            _ => Err(INVALID),
        }
    }
    // Alternate, flush and verify both. A crash before the first durable
    // write leaves the previous decision; never destroy the newest copy first.
    pub fn save(&mut self, d: &mut impl Blocks) -> Result<()> {
        for _ in 0..2 {
            self.seq = self.seq.checked_add(1).ok_or(INVALID)?;
            let s = self.encode();
            if Self::decode(&s, d.capacity()).is_none() {
                return Err(INVALID);
            }
            persist(d, 128 + (self.seq & 1), &s)?;
        }
        Ok(())
    }
    pub fn choose(&mut self, d: &mut impl Blocks, previous: bool) -> Result<u8> {
        if self.phase == INIT {
            return Err("unfinished install: boot matching USB Live");
        }
        if self.phase == TRIED {
            self.phase = BACK;
            self.reason = 1;
            self.save(d)?;
        }
        if previous {
            // While the candidate is pending, "previous" means the last
            // confirmed system, not an unrecorded attempt at the candidate.
            return Ok(if self.valid == 3 && matches!(self.phase, STABLE | BACK) {
                1 - self.active
            } else {
                self.active
            });
        }
        if self.phase == TRIAL {
            self.phase = TRIED;
            self.save(d)?;
            return Ok(1 - self.active);
        }
        Ok(self.active)
    }
    pub fn rollback(&mut self, d: &mut impl Blocks, bad: u8) -> Result<u8> {
        if self.valid & (1 << (1 - bad)) == 0 {
            return Err("no valid slot: boot USB Live; do not format");
        }
        self.valid = 1 << (1 - bad);
        self.active = 1 - bad;
        self.phase = BACK;
        self.reason = 2;
        self.save(d)?;
        Ok(self.active)
    }
}

pub const PATHS: [&[u8]; 11] = [
    fs::KERNEL_PATH,
    b"/bin/sh",
    b"/bin/box",
    b"/bin/net",
    b"/bin/startx",
    b"/bin/tiles",
    b"/bin/hello",
    b"/bin/count",
    b"/bin/copy",
    b"/bin/pixels",
    b"/guide.txt",
];
pub fn manifest<D: Blocks>(v: &mut Volume<D>, s: &mut Sector) -> Result<()> {
    s[48..56].copy_from_slice(b"KIT1L1F2");
    s[56..60].copy_from_slice(&[1, 1, 1, 11]); // ABI, data schema, boot protocol, count
    for (i, path) in PATHS.iter().enumerate() {
        let mut crc = 0;
        let mut size = 0u64;
        v.read(path, |bytes| {
            if size == 0
                && i < 10
                && (!bytes.starts_with(b"\x7fELF\x02\x01")
                    || (i != 0 && bytes.get(7..9) != Some(&[254, 1])))
            {
                return Err(BAD);
            }
            size += bytes.len() as u64;
            crc = fs::crc_more(crc, bytes);
            Ok(())
        })?;
        if size == 0 {
            return Err("empty kit component");
        }
        let at = 64 + 16 * i;
        put(s, at, size);
        s[at + 8..at + 12].copy_from_slice(&crc.to_le_bytes());
        s[at + 12..at + 16].copy_from_slice(&fs::crc(path).to_le_bytes());
    }
    Ok(())
}

pub struct Slice<'a, D> {
    pub disk: &'a mut D,
    pub start: u64,
    pub len: u64,
    pub capacity: u64,
}
impl<D: Blocks> Blocks for Slice<'_, D> {
    fn capacity(&self) -> u64 {
        self.capacity
    }
    fn read(&mut self, l: u64, s: &mut Sector) -> Result<()> {
        if l >= self.capacity {
            return Err(BAD);
        }
        if l >= self.len {
            s.fill(0);
            Ok(())
        } else {
            self.disk.read(self.start + l, s)
        }
    }
    fn write(&mut self, _: u64, _: &Sector) -> Result<()> {
        Err("immutable system")
    }
    fn flush(&mut self) -> Result<()> {
        Ok(())
    }
}
pub fn view<'a, D: Blocks>(d: &'a mut D, start: u64, h: &Sector) -> Slice<'a, D> {
    Slice {
        disk: d,
        start: start + 1,
        len: u32at(h, 8) as u64,
        capacity: u32at(h, 12) as u64,
    }
}
pub fn verify(d: &mut impl Blocks, start: u64, bound: u64, expected: u32) -> Result<Sector> {
    let s = read(d, start)?;
    let n = u32at(&s, 8) as u64;
    if &s[..8] != b"RLIVEE01"
        || fs::crc(&s[..508]) != expected
        || u32at(&s, 508) != expected
        || n < 181
        || n >= bound
        || start + 1 + n > d.capacity()
        || u32at(&s, 12) < n as u32
        || u32at(&s, 60) == 0
    {
        return Err(BAD);
    }
    let mut crc = 0;
    for i in 1..=n {
        crc = fs::crc_more(crc, &read(d, start + i)?)
    }
    if read(d, start + 1)?[510..] != [0x55, 0xaa] {
        return Err("invalid BIOS kit");
    }
    if crc != u32at(&s, 16) {
        return Err("kit image CRC mismatch");
    }
    let mut v = Volume::mount_read_only(view(d, start, &s))?;
    if v.version() != 2 {
        return Err(BAD);
    }
    let mut check = s;
    manifest(&mut v, &mut check)?;
    if check != s {
        return Err(BAD);
    }
    Ok(s)
}
pub fn boot_crc(d: &mut impl Blocks, start: u64) -> Result<u32> {
    let mut crc = 0;
    for l in 0..128 {
        let mut s = read(d, start + l)?;
        if l == 0 {
            s[509] = 64
        }
        crc = fs::crc_more(crc, &s)
    }
    Ok(crc)
}

// Obtain the exact three RustFS format sectors without formatting a disk.
// Resume accepts only zero sectors or bytes the interrupted plan could write.
#[derive(Default)]
pub struct Initial {
    pub pages: [Option<(u64, Sector)>; 3],
}
impl Blocks for Initial {
    fn read(&mut self, _: u64, _: &mut Sector) -> Result<()> {
        Err(INVALID)
    }
    fn write(&mut self, l: u64, s: &Sector) -> Result<()> {
        *self.pages.iter_mut().find(|p| p.is_none()).ok_or(INVALID)? = Some((l, *s));
        Ok(())
    }
    fn flush(&mut self) -> Result<()> {
        Ok(())
    }
}
pub fn boot_sector(src: &mut impl Blocks, l: u64) -> Result<Sector> {
    let mut b = read(src, 129 + l)?;
    if l == 0 {
        b[509] = 64
    }
    Ok(b)
}

pub fn commit(
    out: &mut impl core::fmt::Write,
    src: &mut impl Blocks,
    dst: &mut impl Blocks,
    mut r: Record,
    h: &Sector,
    init: &Initial,
) -> Result<()> {
    let initial = r.phase == INIT;
    let i = if initial { 0 } else { 1 - r.active };
    let kit = u32at(h, 508);
    let n = u32at(h, 8) as u64;
    let name = |i: u8| (b'A' + i) as char;
    if !initial {
        r.phase = COPYING;
        r.valid = 1 << r.active;
        r.reason = 0;
    }
    r.kits[i as usize] = kit;
    r.save(dst)?;
    let start = r.start(i);
    for l in 0..=n {
        if l % 512 == 0 {
            let _ = writeln!(out, "Copy {} {l}/{}", name(i), n + 1);
        }
        dst.write(start + l, &read(src, 128 + l)?)?;
    }
    dst.flush()?;
    verify(dst, start, r.span, kit)?;
    let _ = writeln!(out, "Slot {} verified", name(i));
    if initial {
        for (l, s) in init.pages.iter().flatten() {
            persist(dst, r.data() + l, s)?;
        }
        let len = r.capacity - r.data();
        let data = Slice {
            disk: dst,
            start: r.data(),
            len,
            capacity: len,
        };
        let _v = Volume::mount_read_only(data)?;
        for l in 1..128 {
            dst.write(l, &boot_sector(src, l)?)?;
        }
        dst.flush()?;
        persist(dst, 0, &boot_sector(src, 0)?)?;
        if boot_crc(dst, 0)? != r.boot {
            return Err("boot readback failed");
        }
        r.valid = 1;
        r.phase = STABLE;
        r.save(dst)?;
        let _ = writeln!(
            out,
            "Installation complete id={:016x}. Boot target alone.",
            r.id
        );
    } else {
        r.valid = 3;
        r.phase = READY;
        r.save(dst)?;
        r.phase = TRIAL;
        r.save(dst)?;
        let _ = writeln!(
            out,
            "Trial ready. Boot target; run install confirm in shell."
        );
    }
    Ok(())
}
