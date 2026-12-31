//! RustFS. Compact v2 pointers stay byte-compatible. Wide v3 volumes carry
//! 64-bit addresses in every link, journal destination and allocation counter.
#[cfg(test)]
#[path = "fs_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "../tools/host_buffer.rs"]
mod host_buffer;
#[cfg(not(test))]
use crate::Buffer;
#[cfg(test)]
use host_buffer::Buffer;

pub type Sector = [u8; 512];
pub type Result<T> = core::result::Result<T, &'static str>;
pub trait Blocks {
    fn seal_batch(&self, pages: &mut [Sector]) {
        pages.iter_mut().for_each(seal)
    }
    fn read(&mut self, lba: u64, sector: &mut Sector) -> Result<()>;
    fn write(&mut self, lba: u64, sector: &Sector) -> Result<()>;
    fn flush(&mut self) -> Result<()>;
    fn capacity(&self) -> u64 {
        LBA48_SECTORS
    }
}

pub const KERNEL_PATH: &[u8] = b"/boot/kernel.elf";
pub const VOLUME: u64 = 128;
pub const NAME: usize = 56;
#[allow(dead_code)]
pub const DEFAULT_SECTORS: u64 = 16384;
pub const LBA48_SECTORS: u64 = 1 << 48;
const CHUNK: usize = 8192;
// The in-place save fallback can read ahead by this much.
pub const EDIT_BYTES: usize = 12 * CHUNK;
const ROOT: u64 = 0;
const DIR: u64 = 0xffff_fffe;
const FILE: u64 = 0xffff_ffff;
const TX: usize = 24;
const BANKS: [u64; 2] = [VOLUME + 1, VOLUME + 2 + TX as u64];
const TEMP: u64 = BANKS[1] + 1 + TX as u64;
const START: u64 = TEMP + 1;
// Previously zero padding in both journal formats. The editor's unlinked
// draft can coexist with the staging chain used during a streamed save.
const DRAFT: usize = 492;
const STAGING: usize = 500;
const CRC: usize = 508;

#[path = "fs_check.rs"]
mod check;
#[path = "fs_recovery.rs"]
mod recovery;
#[path = "fs_spool.rs"]
mod spool;
pub const PINNED: &str = "original pinned by recovery; restore or discard first";
pub const UNCERTAIN: &str = "commit uncertain; reboot and inspect before retry";
pub const SAVED: &str = "saved; reopen required (cleanup or read failed)";

// All fields indexed by lba() have the same width for a given layout.
// CRC fields always use 4 bytes, lengths and generations always use 8.
#[derive(Clone, Copy)]
struct Layout {
    word: usize,
    buckets: usize,
    index: usize,
    log: usize,
    high: usize,
    free: usize,
    head: usize,
    count: usize,
    log_len: usize,
    parent: usize,
    link: usize,
    first: usize,
    last: usize,
    len: usize,
    name: usize,
    text: usize,
    inline: usize,
    payload: usize,
}
impl Layout {
    const fn new(word: usize, buckets: usize) -> Self {
        let index = 16 + 6 * word;
        let log = index + word * buckets;
        // The last unused address immediately before DRAFT anchors spools.
        assert!(log + TX * (word + 4) <= DRAFT - word);
        let name = 5 * word + 8;
        let text = name + NAME;
        Self {
            word,
            buckets,
            index,
            log,
            high: 16 + word,
            free: 16 + 2 * word,
            head: 16 + 3 * word,
            count: 16 + 4 * word,
            log_len: 16 + 5 * word,
            parent: word,
            link: 2 * word,
            first: 3 * word,
            last: 4 * word,
            len: 5 * word,
            name,
            text,
            inline: CRC - text,
            payload: CRC - word,
        }
    }
    fn for_size(n: u64) -> Self {
        if n > u32::MAX as u64 {
            WIDE
        } else {
            COMPACT
        }
    }
    fn magic(self) -> &'static [u8; 8] {
        if self.word == 4 {
            b"RUSTLOG2"
        } else {
            b"RUSTLOG3"
        }
    }
    fn get(self, p: &Sector, i: usize) -> u64 {
        if self.word == 8 {
            long(p, i)
        } else {
            get(p, i) as u64
        }
    }
    fn set(self, p: &mut Sector, i: usize, n: u64) {
        if self.word == 8 {
            put_long(p, i, n)
        } else {
            set(p, i, n.try_into().expect("compact address overflow"))
        }
    }
    fn record(self, i: usize) -> usize {
        self.log + i * (self.word + 4)
    }
    fn name(self, p: &Sector) -> &[u8] {
        p[self.name..self.text].split(|&c| c == 0).next().unwrap()
    }
    fn bucket(self, parent: u64, s: &[u8]) -> usize {
        let h = s
            .iter()
            .fold(parent, |acc, &c| acc.wrapping_mul(16777619) ^ c as u64);
        self.index + self.word * (h as usize % self.buckets)
    }
    fn extra(self, size: usize) -> usize {
        size.saturating_sub(self.inline).div_ceil(self.payload)
    }
}
const COMPACT: Layout = Layout::new(4, 64);
const WIDE: Layout = Layout::new(8, 16);
const BAD: &str = "damaged or incompatible RustFS volume";
pub const FULL: &str = "no space left on disk";
pub const MISSING: &str = "not found";
const NOT_DIR: &str = "not a directory";
const EXISTS: &str = "already exists";
const IS_DIR: &str = "is a directory";
const INVALID: &str = "invalid name (1-56 UTF-8 bytes, letters, digits, dot, dash or underscore)";

pub(crate) fn crc(bytes: &[u8]) -> u32 {
    crc_more(0, bytes)
}
pub(crate) fn crc_more(previous: u32, bytes: &[u8]) -> u32 {
    let mut value = !previous;
    for &byte in bytes {
        value ^= byte as u32;
        for _ in 0..8 {
            value = (value >> 1) ^ (0xedb88320 & 0u32.wrapping_sub(value & 1));
        }
    }
    !value
}

pub(crate) fn valid_name(s: &[u8]) -> bool {
    !s.is_empty()
        && s.len() <= NAME
        && s != b"."
        && s != b".."
        && core::str::from_utf8(s).is_ok_and(|name| {
            name.chars()
                .all(|c| c.is_alphanumeric() || matches!(c, '.' | '_' | '-'))
        })
}

fn get(p: &Sector, i: usize) -> u32 {
    u32::from_le_bytes(p[i..i + 4].try_into().unwrap())
}
fn set(p: &mut Sector, i: usize, n: u32) {
    p[i..i + 4].copy_from_slice(&n.to_le_bytes());
}
fn long(p: &Sector, i: usize) -> u64 {
    u64::from_le_bytes(p[i..i + 8].try_into().unwrap())
}
fn put_long(p: &mut Sector, i: usize, n: u64) {
    p[i..i + 8].copy_from_slice(&n.to_le_bytes());
}
pub(crate) fn seal(p: &mut Sector) {
    let sum = crc(&p[..CRC]);
    set(p, CRC, sum);
}
fn intact(p: &Sector) -> bool {
    crc(&p[..CRC]) == get(p, CRC)
}

fn label(sectors: u64) -> Sector {
    let mut tag = [0; 512];
    tag[..8].copy_from_slice(if sectors > u32::MAX as u64 {
        b"RUSTFS03"
    } else {
        b"RUSTFS02"
    });
    put_long(&mut tag, 8, sectors);
    seal(&mut tag);
    tag
}
pub fn geometry(tag: &Sector) -> Result<u64> {
    let n = long(tag, 8);
    if !(START + 1..=LBA48_SECTORS).contains(&n) || *tag != label(n) {
        return Err(BAD);
    }
    Ok(n)
}

#[allow(dead_code)]
pub fn format_new(disk: &mut impl Blocks, sectors: u64) -> Result<()> {
    let tag = label(sectors);
    geometry(&tag)?;
    if sectors > disk.capacity() {
        return Err(BAD);
    }
    let f = Layout::for_size(sectors);
    let mut h = [0; 512];
    h[..8].copy_from_slice(f.magic());
    put_long(&mut h, 8, 1);
    f.set(&mut h, 16, sectors);
    f.set(&mut h, f.high, START);
    f.set(&mut h, f.free, sectors - START);
    seal(&mut h);
    for base in BANKS {
        disk.write(base, &h)?;
    }
    disk.write(VOLUME, &tag)?;
    disk.flush()
}

pub struct Volume<D> {
    // Nonzero only around a serialized graphical editor operation.
    // The persistent owner is stored in the recoverable spool list.
    pub draft_owner: u32,
    pub(crate) disk: D,
    fmt: Layout,
    h: Sector,
    pages: Buffer<Sector, TX>,
    bank: usize,
    cwd: u64,
    failed: bool,
    retiring: u64,
    pub recovered: bool,
    read_only: bool,
    protected: Option<[u64; 2]>,
    mounted_system: bool,
}

fn load_header(disk: &mut impl Blocks, base: u64, end: u64) -> Result<Option<Sector>> {
    let f = Layout::for_size(end);
    let mut h = [0; 512];
    disk.read(base, &mut h)?;
    if !intact(&h)
        || &h[..8] != f.magic()
        || f.get(&h, 16) != end
        || !(START..=end).contains(&f.get(&h, f.high))
        || f.get(&h, f.free) > end - START
        || f.get(&h, f.count) > end - START - f.get(&h, f.free)
        || f.get(&h, f.log_len) > TX as u64
    {
        return Ok(None);
    }
    for i in 0..f.get(&h, f.log_len) as usize {
        let lba = f.get(&h, f.record(i));
        let mut p = [0; 512];
        disk.read(base + 1 + i as u64, &mut p)?;
        if !(TEMP..f.get(&h, f.high)).contains(&lba)
            || !intact(&p)
            || get(&p, CRC) != get(&h, f.record(i) + f.word)
        {
            return Ok(None);
        }
    }
    Ok(Some(h))
}

// Retained only in kernel memory; callers cannot supply raw sector addresses.
pub struct NameScan {
    generation: u64,
    parent: u64,
    bucket: usize,
    next: u64,
    left: u64,
}

impl<D: Blocks> Volume<D> {
    pub fn start_names(&mut self, path: &[u8]) -> Result<NameScan> {
        let parent = self.resolve(path)?;
        if self.fmt.get(&self.node(parent)?, 0) != DIR {
            return Err(NOT_DIR);
        }
        Ok(NameScan {
            generation: long(&self.h, 8),
            parent,
            bucket: 0,
            next: ROOT,
            left: self.fmt.get(&self.h, self.fmt.count),
        })
    }

    // Bound work by index nodes visited, even for sparse directories.
    #[cfg(test)]
    pub fn scan_names(&mut self, scan: &mut NameScan, mut show: impl FnMut(&[u8])) -> Result<bool> {
        self.scan_entries(scan, |name, _, _| show(name))
    }

    pub fn scan_percent(&self, scan: &NameScan) -> u64 {
        let total = self.fmt.get(&self.h, self.fmt.count);
        (total - scan.left) * 100 / total.max(1)
    }

    pub fn scan_entries(
        &mut self,
        scan: &mut NameScan,
        mut show: impl FnMut(&[u8], bool, usize),
    ) -> Result<bool> {
        if scan.generation != long(&self.h, 8) {
            return Err("volume changed");
        }
        let f = self.fmt;
        for _ in 0..42 {
            while scan.next == ROOT {
                if scan.bucket == f.buckets {
                    return if scan.left == 0 { Ok(true) } else { Err(BAD) };
                }
                scan.next = f.get(&self.h, f.index + f.word * scan.bucket);
                scan.bucket += 1;
            }
            scan.left = scan.left.checked_sub(1).ok_or(BAD)?;
            let p = self.node(scan.next)?;
            if f.get(&p, f.parent) == scan.parent {
                show(f.name(&p), f.get(&p, 0) == DIR, long(&p, f.len) as usize);
            }
            scan.next = f.get(&p, f.link);
        }
        Ok(false)
    }

    // Stage 2 sees committed pages even before the next checkpoint. It must
    // never perform recovery writes or discard the editor's draft.
    pub fn mount_read_only(mut disk: D) -> Result<Self> {
        let mut tag = [0; 512];
        disk.read(VOLUME, &mut tag)?;
        let end = geometry(&tag)?;
        if end > disk.capacity() {
            return Err("volume exceeds device capacity");
        }
        let f = Layout::for_size(end);
        let a = load_header(&mut disk, BANKS[0], end)?;
        let b = load_header(&mut disk, BANKS[1], end)?;
        let recovered = a.is_none() || b.is_none();
        let (bank, h) = match (a, b) {
            (Some(x), Some(y)) if long(&y, 8) > long(&x, 8) => (1, y),
            (Some(x), _) => (0, x),
            (None, Some(y)) => (1, y),
            _ => return Err(BAD),
        };
        let mut pages = Buffer::<Sector, TX>::filled([0; 512])?;
        for (i, p) in pages
            .iter_mut()
            .enumerate()
            .take(f.get(&h, f.log_len) as usize)
        {
            disk.read(BANKS[bank] + 1 + i as u64, p)?;
            if !intact(p) || get(p, CRC) != get(&h, f.record(i) + f.word) {
                return Err(BAD);
            }
        }
        Ok(Self {
            draft_owner: 0,
            read_only: true,
            protected: None,
            mounted_system: false,
            disk,
            fmt: f,
            h,
            pages,
            bank,
            cwd: ROOT,
            retiring: 0,
            failed: false,
            recovered,
        })
    }

    #[allow(dead_code)]
    pub fn into_disk(self) -> D {
        self.disk
    }

    pub fn mount(disk: D) -> Result<Self> {
        let mut v = Self::mount_read_only(disk)?;
        v.read_only = false;
        if v.fmt.get(&v.h, STAGING) != 0 {
            v.transaction(|v| v.discard_temp())?;
        }
        v.discard_draft()?;
        v.reap_spools(|_| false)?;
        Ok(v)
    }

    // Protect by resolved node ID, including relative paths and aliases.
    pub fn protect_boot(mut self) -> Result<Self> {
        self.protected = Some([self.resolve(b"/boot")?, self.resolve(KERNEL_PATH)?]);
        Ok(self)
    }

    #[allow(dead_code)]
    pub fn mount_system(&mut self) -> Result<()> {
        self.protected = Some([self.resolve(b"/bin")?, self.resolve(b"/boot")?]);
        self.mounted_system = true;
        Ok(())
    }

    // The two immutable mountpoints live in the data tree. Resolve the
    // working directory separately when a program uses a relative name.
    #[allow(dead_code)]
    pub fn system_cwd(&self, path: &[u8]) -> Option<&'static [u8]> {
        if !self.mounted_system {
            return None;
        }
        let [bin, boot] = self.protected?;
        let mut parts = path
            .split(|b| *b == b'/')
            .filter(|p| !p.is_empty() && *p != b".");
        if parts.clone().any(|p| p == b"..") {
            return None;
        }
        if path.starts_with(b"/") || self.cwd == ROOT {
            return matches!(parts.next()?, b"bin" | b"boot").then_some(b"/");
        }
        if self.cwd == bin {
            Some(b"/bin")
        } else if self.cwd == boot {
            Some(b"/boot")
        } else {
            None
        }
    }

    fn writable(&mut self, id: u64) -> Result<()> {
        if self.protected.is_some_and(|ids| ids.contains(&id)) {
            return Err("protected boot file");
        }
        self.check_pin(id)
    }

    fn ready(&self) -> Result<()> {
        if self.failed {
            Err("disk error, reboot before accessing files")
        } else {
            Ok(())
        }
    }

    pub fn version(&self) -> u64 {
        if self.fmt.word == 4 {
            2
        } else {
            3
        }
    }

    pub fn space(&self) -> Result<(u64, u64, u64)> {
        let f = self.fmt;
        self.ready()?;
        Ok((
            f.get(&self.h, 16) - START,
            f.get(&self.h, f.free),
            f.get(&self.h, f.count),
        ))
    }

    fn log_len(&self) -> usize {
        let f = self.fmt;
        f.get(&self.h, f.log_len) as usize
    }
    fn slot(&self, id: u64) -> Option<usize> {
        let f = self.fmt;
        (0..self.log_len()).find(|&i| f.get(&self.h, f.record(i)) == id)
    }
    fn check(&self, id: u64) -> Result<()> {
        let f = self.fmt;
        if (TEMP..f.get(&self.h, f.high)).contains(&id) {
            Ok(())
        } else {
            Err(BAD)
        }
    }
    fn page(&mut self, id: u64) -> Result<Sector> {
        self.ready()?;
        self.check(id)?;
        if let Some(i) = self.slot(id) {
            return Ok(self.pages[i]);
        }
        let mut p = [0; 512];
        if let Err(e) = self.disk.read(id, &mut p) {
            self.failed = true;
            return Err(e);
        }
        if !intact(&p) {
            return Err("sector checksum mismatch");
        }
        Ok(p)
    }

    fn stage(&mut self, id: u64, p: Sector) -> Result<()> {
        let f = self.fmt;
        self.check(id)?;
        let n = self.log_len();
        let i = self.slot(id).unwrap_or(n);
        if i >= TX {
            return Err("transaction overflow");
        }
        if i == n {
            f.set(&mut self.h, f.log_len, n as u64 + 1);
        }
        f.set(&mut self.h, f.record(i), id);
        self.pages[i] = p;
        Ok(())
    }

    // Before recycling the other log, finish the previous commit at its home LBAs.
    // The active log still covers a reset halfway through this checkpoint.
    fn begin(&mut self) -> Result<()> {
        if self.read_only {
            return Err("read-only volume");
        }
        let f = self.fmt;
        self.ready()?;
        self.failed = true;
        for i in 0..self.log_len() {
            self.disk
                .write(f.get(&self.h, f.record(i)), &self.pages[i])?;
        }
        if self.log_len() != 0 {
            self.disk.flush()?;
        }
        f.set(&mut self.h, f.log_len, 0);
        self.failed = false;
        Ok(())
    }

    fn commit(&mut self) -> Result<()> {
        self.failed = true;
        let bank = 1 - self.bank;
        let base = BANKS[bank];
        let count = self.log_len();
        self.disk.seal_batch(&mut self.pages[..count]);
        for i in 0..self.log_len() {
            set(
                &mut self.h,
                self.fmt.record(i) + self.fmt.word,
                get(&self.pages[i], CRC),
            );
            self.disk.write(base + 1 + i as u64, &self.pages[i])?;
        }
        self.disk.flush()?;
        let generation = long(&self.h, 8).checked_add(1).ok_or(BAD)?;
        put_long(&mut self.h, 8, generation);
        seal(&mut self.h);
        self.disk
            .write(base, &self.h)
            .and_then(|_| self.disk.flush())
            .map_err(|_| UNCERTAIN)?;
        self.bank = bank;
        self.failed = false;
        Ok(())
    }

    // After publishing the boot file, leave its committed version in both
    // journal generations. The guest normally checkpoints on the next write.
    #[allow(dead_code)]
    pub fn checkpoint(&mut self) -> Result<()> {
        self.transaction(|_| Ok(()))
    }

    fn transaction(&mut self, change: impl FnOnce(&mut Self) -> Result<()>) -> Result<()> {
        self.begin()?;
        let saved = self.h;
        if let Err(e) = change(self) {
            self.h = saved;
            return Err(e);
        }
        self.commit()
    }

    fn allocate(&mut self) -> Result<u64> {
        let f = self.fmt;
        let left = f.get(&self.h, f.free);
        if left == 0 {
            return Err(FULL);
        }
        let mut id = f.get(&self.h, f.head);
        if id == 0 {
            id = f.get(&self.h, f.high);
            if id >= f.get(&self.h, 16) {
                return Err(BAD);
            }
            f.set(&mut self.h, f.high, id + 1);
        } else {
            let next = f.get(&self.page(id)?, 0);
            if next != 0 {
                self.check(next)?;
            }
            f.set(&mut self.h, f.head, next);
        }
        f.set(&mut self.h, f.free, left - 1);
        Ok(id)
    }

    fn release(&mut self, first: u64, last: u64, count: usize) -> Result<()> {
        let f = self.fmt;
        self.check(first)?;
        let mut p = self.page(last)?;
        if f.get(&p, 0) != 0 {
            return Err(BAD);
        }
        let left = f.get(&self.h, f.free) as usize + count;
        if left > (f.get(&self.h, 16) - START) as usize {
            return Err(BAD);
        }
        f.set(&mut p, 0, f.get(&self.h, f.head));
        self.stage(last, p)?;
        f.set(&mut self.h, f.head, first);
        f.set(&mut self.h, f.free, left as u64);
        Ok(())
    }
    fn node(&mut self, id: u64) -> Result<Sector> {
        let f = self.fmt;
        if id == ROOT {
            let mut p = [0; 512];
            f.set(&mut p, 0, DIR);
            return Ok(p);
        }
        let p = self.page(id)?;
        let n = f.extra(long(&p, f.len) as usize);
        if !matches!(f.get(&p, 0), DIR | FILE)
            || !valid_name(f.name(&p))
            || (f.get(&p, 0) == DIR && long(&p, f.len) != 0)
            || n >= (f.get(&self.h, 16) - START) as usize
            || (n == 0) != (f.get(&p, f.first) == 0)
            || (n == 0) != (f.get(&p, f.last) == 0)
        {
            return Err(BAD);
        }
        Ok(p)
    }

    fn child(&mut self, parent: u64, s: &[u8]) -> Result<Option<u64>> {
        let f = self.fmt;
        let mut id = f.get(&self.h, f.bucket(parent, s));
        for _ in 0..f.get(&self.h, f.count) {
            if id == 0 {
                break;
            }
            let p = self.node(id)?;
            if f.get(&p, f.parent) == parent && f.name(&p) == s {
                return Ok(Some(id));
            }
            id = f.get(&p, f.link);
        }
        if id != 0 {
            return Err(BAD);
        }
        Ok(None)
    }

    fn resolve(&mut self, path: &[u8]) -> Result<u64> {
        let f = self.fmt;
        self.ready()?;
        let mut id = if path.starts_with(b"/") {
            ROOT
        } else {
            self.cwd
        };
        for part in path.split(|&b| b == b'/') {
            let p = self.node(id)?;
            if f.get(&p, 0) != DIR {
                return Err(NOT_DIR);
            }
            match part {
                b"" | b"." => (),
                b".." => id = f.get(&p, f.parent),
                s if valid_name(s) => id = self.child(id, s)?.ok_or(MISSING)?,
                _ => return Err(INVALID),
            }
        }
        Ok(id)
    }

    fn parent_name<'a>(&mut self, path: &'a [u8]) -> Result<(u64, &'a [u8])> {
        let cut = path.iter().rposition(|&b| b == b'/').map_or(0, |i| i + 1);
        let parent = self.resolve(&path[..cut])?;
        if self.mounted_system && self.protected.is_some_and(|ids| ids.contains(&parent)) {
            return Err("protected boot file");
        }
        let s = &path[cut..];
        if !valid_name(s) {
            return Err(INVALID);
        }
        Ok((parent, s))
    }

    fn link(&mut self, id: u64, p: &mut Sector, parent: u64, s: &[u8]) {
        let f = self.fmt;
        let b = f.bucket(parent, s);
        f.set(p, f.parent, parent);
        f.set(p, f.link, f.get(&self.h, b));
        f.set(&mut self.h, b, id);
        p[f.name..f.text].fill(0);
        p[f.name..f.name + s.len()].copy_from_slice(s);
    }

    fn unlink(&mut self, id: u64, p: &Sector) -> Result<()> {
        let f = self.fmt;
        let b = f.bucket(f.get(p, f.parent), f.name(p));
        let mut prev = f.get(&self.h, b);
        let next = f.get(p, f.link);
        if prev == id {
            f.set(&mut self.h, b, next);
            return Ok(());
        }
        for _ in 0..f.get(&self.h, f.count) {
            if prev == 0 {
                break;
            }
            let mut q = self.node(prev)?;
            if f.get(&q, f.link) == id {
                f.set(&mut q, f.link, next);
                return self.stage(prev, q);
            }
            prev = f.get(&q, f.link);
        }
        Err(BAD)
    }

    fn create(&mut self, parent: u64, s: &[u8], kind: u64) -> Result<(u64, Sector)> {
        let f = self.fmt;
        let id = self.allocate()?;
        let mut p = [0; 512];
        f.set(&mut p, 0, kind);
        self.link(id, &mut p, parent, s);
        let count = f.get(&self.h, f.count);
        f.set(&mut self.h, f.count, count + 1);
        Ok((id, p))
    }

    pub fn mkdir(&mut self, mut path: &[u8]) -> Result<()> {
        while path.ends_with(b"/") {
            path = &path[..path.len() - 1];
        }
        let (parent, s) = self.parent_name(path)?;
        if self.child(parent, s)?.is_some() {
            return Err(EXISTS);
        }
        self.transaction(|v| {
            let (id, p) = v.create(parent, s, DIR)?;
            v.stage(id, p)
        })
    }

    #[allow(dead_code)]
    pub fn cwd_id(&self) -> u64 {
        self.cwd
    }
    #[allow(dead_code)]
    pub fn switch_cwd(&mut self, id: u64) {
        self.cwd = id;
    }
    pub fn cd(&mut self, path: &[u8]) -> Result<()> {
        let f = self.fmt;
        let id = self.resolve(if path.is_empty() { b"/" } else { path })?;
        if f.get(&self.node(id)?, 0) != DIR {
            return Err(NOT_DIR);
        }
        self.cwd = id;
        Ok(())
    }

    fn depth(&mut self, mut id: u64, avoid: u64) -> Result<usize> {
        let f = self.fmt;
        let mut n = 0;
        while id != ROOT {
            if id == avoid {
                return Err("directory in use");
            }
            if n == f.get(&self.h, f.count) as usize {
                return Err(BAD);
            }
            id = f.get(&self.node(id)?, f.parent);
            n += 1;
        }
        Ok(n)
    }

    pub fn pwd(&mut self, mut print: impl FnMut(&[u8])) -> Result<()> {
        let f = self.fmt;
        self.ready()?;
        let mut depth = self.depth(self.cwd, ROOT)?;
        if depth == 0 {
            print(b"/");
        }
        // Walk arbitrarily deep trees in small windows without recursion.
        let mut window = [0; 64];
        while depth > 0 {
            let mut id = self.cwd;
            let take = depth.min(window.len());
            for _ in 0..depth - take {
                id = f.get(&self.node(id)?, f.parent);
            }
            for item in &mut window[..take] {
                *item = id;
                id = f.get(&self.node(id)?, f.parent);
            }
            for &id in window[..take].iter().rev() {
                print(b"/");
                print(f.name(&self.node(id)?));
            }
            depth -= take;
        }
        Ok(())
    }

    fn children(
        &mut self,
        parent: u64,
        mut visit: impl FnMut(&Sector) -> Result<()>,
    ) -> Result<()> {
        let f = self.fmt;
        let mut left = f.get(&self.h, f.count);
        for b in 0..f.buckets {
            let mut id = f.get(&self.h, f.index + f.word * b);
            while id != ROOT {
                left = left.checked_sub(1).ok_or(BAD)?;
                let p = self.node(id)?;
                if f.get(&p, f.parent) == parent {
                    visit(&p)?;
                }
                id = f.get(&p, f.link);
            }
        }
        if left != 0 {
            return Err(BAD);
        }
        Ok(())
    }

    pub fn ls(&mut self, path: &[u8], mut show: impl FnMut(&[u8], bool, usize)) -> Result<()> {
        let f = self.fmt;
        let id = self.resolve(path)?;
        let p = self.node(id)?;
        if f.get(&p, 0) == FILE {
            show(f.name(&p), false, long(&p, f.len) as usize);
            return Ok(());
        }
        self.children(id, |e| {
            show(f.name(e), f.get(e, 0) == DIR, long(e, f.len) as usize);
            Ok(())
        })
    }

    pub fn remove(&mut self, path: &[u8], dir: bool) -> Result<()> {
        let f = self.fmt;
        let id = self.resolve(path)?;
        self.writable(id)?;
        if id == ROOT {
            return Err("directory in use");
        }
        let p = self.node(id)?;
        if (f.get(&p, 0) == DIR) != dir {
            return Err(if dir { NOT_DIR } else { IS_DIR });
        }
        if dir {
            self.depth(self.cwd, id)?;
            self.children(id, |_| Err("directory not empty"))?;
        }
        self.transaction(|v| {
            v.unlink(id, &p)?;
            let n = f.extra(long(&p, f.len) as usize);
            if n > 0 {
                v.release(f.get(&p, f.first), f.get(&p, f.last), n)?;
            }
            v.free_node(id)?;
            let count = f.get(&v.h, f.count);
            f.set(&mut v.h, f.count, count - 1);
            Ok(())
        })
    }

    fn free_node(&mut self, id: u64) -> Result<()> {
        let f = self.fmt;
        let mut unused = [0; 512];
        f.set(&mut unused, 0, f.get(&self.h, f.head));
        self.stage(id, unused)?;
        f.set(&mut self.h, f.head, id);
        let free = f.get(&self.h, f.free);
        f.set(&mut self.h, f.free, free + 1);
        Ok(())
    }

    pub fn rename(&mut self, src: &[u8], dest: &[u8]) -> Result<()> {
        let id = self.resolve(src)?;
        self.writable(id)?;
        if id == ROOT {
            return Err("cannot move root");
        }
        let mut p = self.node(id)?;
        let (parent, s) = self.parent_name(dest)?;
        if self.child(parent, s)?.is_some() {
            return Err(EXISTS);
        }
        self.depth(parent, id)?;
        self.transaction(|v| {
            v.unlink(id, &p)?;
            v.link(id, &mut p, parent, s);
            v.stage(id, p)
        })
    }

    // Namespace operations for the application file service. A directory
    // entry's sector number identifies the file until its final unlink.
    #[allow(dead_code)]
    pub fn metadata(&mut self, path: &[u8]) -> Result<(u64, usize, bool)> {
        let id = self.resolve(path)?;
        let node = self.node(id)?;
        Ok((
            id,
            long(&node, self.fmt.len) as usize,
            self.fmt.get(&node, 0) == DIR,
        ))
    }

    #[allow(dead_code)]
    pub fn check_writable(&mut self, id: u64) -> Result<()> {
        self.writable(id)
    }

    // Atomically move a regular file, optionally replacing another. Re-read
    // the source after unlinking the target: both can share a hash chain.
    #[allow(dead_code)]
    pub fn replace_name(&mut self, src: &[u8], dst: &[u8]) -> Result<()> {
        let (id, _) = self.mutable_file(src)?.ok_or(MISSING)?;
        let target = self.mutable_file(dst)?;
        let (parent, name) = self.parent_name(dst)?;
        if target.as_ref().is_some_and(|(other, _)| *other == id) {
            return Err("same file");
        }
        let f = self.fmt;
        self.transaction(|v| {
            if let Some((other, node)) = target {
                v.unlink(other, &node)?;
                v.free_data(&node)?;
                v.free_node(other)?;
                let count = f.get(&v.h, f.count).checked_sub(1).ok_or(BAD)?;
                f.set(&mut v.h, f.count, count);
            }
            let mut p = v.node(id)?;
            v.unlink(id, &p)?;
            v.link(id, &mut p, parent, name);
            v.stage(id, p)
        })
    }

    fn file(&mut self, path: &[u8]) -> Result<Option<(u64, Sector)>> {
        let f = self.fmt;
        let (parent, s) = self.parent_name(path)?;
        let Some(id) = self.child(parent, s)? else {
            return Ok(None);
        };
        let p = self.node(id)?;
        if f.get(&p, 0) == DIR {
            return Err(IS_DIR);
        }
        Ok(Some((id, p)))
    }

    fn mutable_file(&mut self, path: &[u8]) -> Result<Option<(u64, Sector)>> {
        let file = self.file(path)?;
        if let Some((id, _)) = file {
            self.writable(id)?;
        }
        Ok(file)
    }

    // The ELF and program headers fit in the inline bytes of either format.
    #[allow(dead_code)]
    pub fn inspect<R>(
        &mut self,
        path: &[u8],
        check: impl FnOnce(usize, &[u8]) -> Result<R>,
    ) -> Result<R> {
        let (_, node) = self.file(path)?.ok_or(MISSING)?;
        let len = long(&node, self.fmt.len) as usize;
        let start = self.fmt.text;
        check(len, &node[start..start + len.min(self.fmt.inline)])
    }

    pub fn touch(&mut self, path: &[u8]) -> Result<()> {
        if self.mutable_file(path)?.is_none() {
            self.write(path, b"")?;
        }
        Ok(())
    }

    pub fn read(&mut self, path: &[u8], mut emit: impl FnMut(&[u8]) -> Result<()>) -> Result<()> {
        let f = self.fmt;
        let (_, p) = self.file(path)?.ok_or(MISSING)?;
        let size = long(&p, f.len) as usize;
        let inside = size.min(f.inline);
        emit(&p[f.text..f.text + inside])?;
        let mut left = size - inside;
        let mut id = f.get(&p, f.first);
        while left != 0 {
            let page = self.page(id)?;
            let n = left.min(f.payload);
            emit(&page[f.word..f.word + n])?;
            left -= n;
            if left == 0 && f.get(&p, f.last) != id {
                return Err(BAD);
            }
            id = f.get(&page, 0);
        }
        if id != 0 {
            return Err(BAD);
        }
        Ok(())
    }
    pub fn edit_capacity(&mut self, path: &[u8]) -> Result<usize> {
        let f = self.fmt;
        let file = self.mutable_file(path)?;
        let free = f.get(&self.h, f.free) as usize;
        let blocks = match file {
            Some((_, p)) => free + f.extra(long(&p, f.len) as usize),
            None => free.checked_sub(1).ok_or(FULL)?,
        };
        Ok(f.inline + blocks * f.payload)
    }

    fn discard_temp(&mut self) -> Result<()> {
        let p = self.page(TEMP)?;
        self.free_data(&p)?;
        self.fmt.set(&mut self.h, STAGING, 0);
        Ok(())
    }

    fn free_data(&mut self, p: &Sector) -> Result<()> {
        let f = self.fmt;
        let count = f.extra(long(p, f.len) as usize);
        if count > 0 {
            self.release(f.get(p, f.first), f.get(p, f.last), count)?;
        }
        Ok(())
    }

    // A draft is never linked to a directory. Allocation and the journal
    // pointer commit together, so even an interrupted spill can be reclaimed.
    fn draft_node(&mut self) -> Result<(u64, Sector)> {
        if self.draft_owner != 0 {
            return self.spool_for(self.draft_owner)?.ok_or(BAD);
        }
        let f = self.fmt;
        let id = f.get(&self.h, DRAFT);
        if id < START {
            return Err(BAD);
        }
        let p = self.page(id)?;
        if f.get(&p, 0) != FILE || p[f.name] != 0 {
            return Err(BAD);
        }
        Ok((id, p))
    }

    fn ensure_draft(&mut self) -> Result<(u64, Sector)> {
        if self.draft_owner != 0 {
            self.download(self.draft_owner, &[])?;
            return self.draft_node();
        }
        let f = self.fmt;
        if f.get(&self.h, DRAFT) == 0 {
            self.transaction(|v| {
                let id = v.allocate()?;
                let mut p = [0; 512];
                f.set(&mut p, 0, FILE);
                f.set(&mut v.h, DRAFT, id);
                v.stage(id, p)
            })?;
        }
        self.draft_node()
    }

    pub fn discard_draft(&mut self) -> Result<()> {
        let pid = self.draft_owner;
        if pid != 0 {
            return self.reap_spools(|id| id != pid);
        }
        let f = self.fmt;
        if f.get(&self.h, DRAFT) == 0 {
            return Ok(());
        }
        let (id, p) = self.draft_node()?;
        self.transaction(|v| {
            v.free_data(&p)?;
            v.free_node(id)?;
            f.set(&mut v.h, DRAFT, 0);
            Ok(())
        })
    }

    // Align the spilled bytes with a possible append to the original. The
    // padding covers at most one partial data sector plus the inline area.
    pub fn draft_padding(&self, original: usize) -> usize {
        let f = self.fmt;
        original.min(f.inline) + original.saturating_sub(f.inline) % f.payload
    }

    pub fn spill(&mut self, offset: usize, data: &[u8]) -> Result<FileCursor> {
        let f = self.fmt;
        let new = if self.draft_owner == 0 {
            f.get(&self.h, DRAFT) == 0
        } else {
            self.spool_for(self.draft_owner)?.is_none()
        };
        let old_len = if new {
            0
        } else {
            long(&self.draft_node()?.1, f.len) as usize
        };
        let needed = new as usize
            + f.extra(offset + data.len())
                .saturating_sub(f.extra(old_len));
        if needed > f.get(&self.h, f.free) as usize {
            return Err(FULL);
        }
        let (id, mut p) = self.ensure_draft()?;
        if old_len == 0 && offset > 0 && offset < 1024 {
            p = self.store(Some((id, p)), 0, b"", &[0; 1024][..offset], true)?;
        }
        if long(&p, f.len) as usize != offset {
            return Err(BAD);
        }
        let fresh = self.store(Some((id, p)), 0, b"", data, true)?;
        Ok(self.cursor(id, fresh))
    }

    pub fn draft_room(&self, len: usize) -> usize {
        let f = self.fmt;
        let blocks = f.extra(len) + f.get(&self.h, f.free) as usize;
        f.inline + blocks * f.payload - len
    }

    // Link a new file, replace the whole file, or splice the aligned draft
    // onto an existing tail. All three take a single journal transaction.
    pub fn publish_draft(
        &mut self,
        path: &[u8],
        prefix: usize,
        length: usize,
        rest: &[u8],
    ) -> Result<()> {
        let f = self.fmt;
        let (draft, mut fresh) = self.draft_node()?;
        let (parent, name) = self.parent_name(path)?;
        let old = self.mutable_file(path)?;
        let pad = self.draft_padding(prefix);
        let saved = length.checked_sub(rest.len()).ok_or(BAD)?;
        if saved < prefix || long(&fresh, f.len) as usize != saved - prefix + pad {
            return Err(BAD);
        }
        if !rest.is_empty()
            && (old.is_none()
                || saved != f.inline + f.extra(saved) * f.payload
                || rest.len() > 2 * f.payload)
        {
            return Err(FULL);
        }
        self.transaction(|v| {
            v.retire()?;
            if v.draft_owner == 0 {
                f.set(&mut v.h, DRAFT, 0);
            } else {
                v.detach_draft(draft)?;
                f.set(&mut fresh, 0, FILE);
            }
            let Some((id, mut node)) = old else {
                if prefix != 0 {
                    return Err(BAD);
                }
                v.link(draft, &mut fresh, parent, name);
                let count = f.get(&v.h, f.count);
                f.set(&mut v.h, f.count, count + 1);
                return v.stage(draft, fresh);
            };
            if prefix == 0 {
                v.free_data(&node)?;
            } else if long(&node, f.len) as usize != prefix {
                return Err(BAD);
            }
            let mut first = f.get(&fresh, f.first);
            if prefix <= f.inline {
                node[f.text + prefix..CRC].copy_from_slice(&fresh[f.text + prefix..CRC]);
                f.set(&mut node, f.first, first);
            } else {
                let tail_id = f.get(&node, f.last);
                let mut tail = v.page(tail_id)?;
                let skip = pad - f.inline;
                if skip != 0 {
                    let part = v.page(first)?;
                    tail[f.word + skip..CRC].copy_from_slice(&part[f.word + skip..CRC]);
                    v.free_node(first)?;
                    first = f.get(&part, 0);
                }
                f.set(&mut tail, 0, first);
                v.stage(tail_id, tail)?;
            }
            if first != 0 || prefix <= f.inline {
                f.set(&mut node, f.last, f.get(&fresh, f.last));
            }
            v.free_node(draft)?;
            // On a full disk the draft node and the alignment sector
            // themselves can hold the final one or two sectors of text.
            for bytes in rest.chunks(f.payload) {
                let next = v.allocate()?;
                let last = f.get(&node, f.last);
                if last == 0 {
                    f.set(&mut node, f.first, next);
                } else {
                    let mut page = v.page(last)?;
                    f.set(&mut page, 0, next);
                    v.stage(last, page)?;
                }
                let mut page = [0; 512];
                page[f.word..f.word + bytes.len()].copy_from_slice(bytes);
                v.stage(next, page)?;
                f.set(&mut node, f.last, next);
            }
            put_long(&mut node, f.len, length as u64);
            v.stage(id, node)
        })
    }

    pub fn write(&mut self, path: &[u8], data: &[u8]) -> Result<()> {
        let f = self.fmt;
        if data.len() > self.edit_capacity(path)? {
            return Err(FULL);
        }
        let old = self.mutable_file(path)?;
        let (parent, s) = self.parent_name(path)?;
        let free = f.get(&self.h, f.free) as usize;
        // Never publish more than one batch through a live directory entry.
        if f.extra(data.len()) > TX - 6 {
            if f.extra(data.len()) + old.is_none() as usize > free {
                return Err(FULL);
            }
            let mut temp = [0; 512];
            f.set(&mut temp, 0, FILE);
            let fresh = self.store(Some((TEMP, temp)), parent, s, data, false)?;
            self.publish_file(old, parent, s, &fresh)
        } else {
            self.store(old, parent, s, data, false).map(|_| ())
        }
    }

    fn publish_file(
        &mut self,
        old: Option<(u64, Sector)>,
        parent: u64,
        s: &[u8],
        fresh: &Sector,
    ) -> Result<()> {
        let f = self.fmt;
        self.transaction(|v| {
            let (id, mut p) = match old {
                Some(pair) => pair,
                None => v.create(parent, s, FILE)?,
            };
            v.retire()?;
            v.free_data(&p)?;
            p[f.first..f.name].copy_from_slice(&fresh[f.first..f.name]);
            p[f.text..CRC].copy_from_slice(&fresh[f.text..CRC]);
            f.set(&mut v.h, STAGING, 0);
            v.stage(id, p)
        })
    }

    // Keep a live prefix up to and including the last partially changed
    // sector. Only the suffix is staged. Link, length, partial sector, point
    // retirement and release of the old tail are one journal transaction.
    pub fn replace_tail(
        &mut self,
        path: &[u8],
        prefix: usize,
        length: usize,
        mut fill: impl FnMut(&mut Self, &mut [u8]) -> Result<()>,
    ) -> Result<()> {
        let f = self.fmt;
        if prefix <= f.inline || prefix > length {
            return Err(BAD);
        }
        let (id, mut node) = self.mutable_file(path)?.ok_or(MISSING)?;
        let old = long(&node, f.len) as usize;
        if prefix > old {
            return Err(BAD);
        }
        let keep = f.extra(prefix);
        let end = f.inline + keep * f.payload;
        let tail = length.saturating_sub(end);
        if tail.div_ceil(f.payload) > f.get(&self.h, f.free) as usize {
            return Err(FULL);
        }
        let mut cur = self.cursor(id, node);
        cur.chunk(self, prefix - 1)?;
        let mut block = cur.block;
        let cut = f.get(&block, 0);
        fill(
            self,
            &mut block[f.word + prefix - cur.start..f.word + length.min(end) - cur.start],
        )?;
        let mut pad = f.inline;
        let mut first = 0;
        let mut last = cur.block_id;
        if tail != 0 {
            let fresh = self.stage_stream(f.inline + tail, |v, out| {
                out[..pad].fill(0);
                let result = fill(v, &mut out[pad..]);
                pad = 0;
                result
            })?;
            first = f.get(&fresh, f.first);
            last = f.get(&fresh, f.last);
        }
        self.transaction(|v| {
            v.retire()?;
            if keep < f.extra(old) {
                v.release(cut, f.get(&node, f.last), f.extra(old) - keep)?
            }
            f.set(&mut v.h, STAGING, 0);
            f.set(&mut block, 0, first);
            f.set(&mut node, f.last, last);
            put_long(&mut node, f.len, length as u64);
            v.stage(cur.block_id, block)?;
            v.stage(id, node)
        })
    }

    // Build an invisible chain, then switch the node in one commit.
    pub fn replace_stream(
        &mut self,
        path: &[u8],
        length: usize,
        mut fill: impl FnMut(&mut Self, &mut [u8]) -> Result<()>,
    ) -> Result<()> {
        let f = self.fmt;
        if length <= CHUNK {
            let mut buffer = Buffer::<u8, CHUNK>::filled(0)?;
            fill(self, &mut buffer[..length])?;
            return self.write(path, &buffer[..length]);
        }
        let old = self.mutable_file(path)?;
        let (parent, s) = self.parent_name(path)?;
        if f.extra(length) + old.is_none() as usize > f.get(&self.h, f.free) as usize {
            return Err(FULL);
        }
        let fresh = self.stage_stream(length, fill)?;
        self.publish_file(old, parent, s, &fresh)
    }

    // Collapse a fragmented section of the piece table without publishing it.
    pub fn compact_draft(
        &mut self,
        length: usize,
        fill: impl FnMut(&mut Self, &mut [u8]) -> Result<()>,
    ) -> Result<FileCursor> {
        let f = self.fmt;
        let new = if self.draft_owner == 0 {
            f.get(&self.h, DRAFT) == 0
        } else {
            self.spool_for(self.draft_owner)?.is_none()
        };
        let needed = f.extra(length) + usize::from(new);
        if needed > f.get(&self.h, f.free) as usize {
            return Err(FULL);
        }
        let (id, old) = self.ensure_draft()?;
        let mut fresh = self.stage_stream(length, fill)?;
        if self.draft_owner != 0 {
            for field in [0, f.parent, f.link] {
                f.set(&mut fresh, field, f.get(&old, field));
            }
        }
        self.transaction(|v| {
            v.free_data(&old)?;
            f.set(&mut v.h, STAGING, 0);
            v.stage(id, fresh)
        })?;
        Ok(self.cursor(id, fresh))
    }

    fn stage_stream(
        &mut self,
        length: usize,
        mut fill: impl FnMut(&mut Self, &mut [u8]) -> Result<()>,
    ) -> Result<Sector> {
        let f = self.fmt;
        let mut buffer = Buffer::<u8, CHUNK>::filled(0)?;
        let result = (|| {
            let mut fresh = [0; 512];
            f.set(&mut fresh, 0, FILE);
            let mut left = length;
            while left != 0 {
                let n = left.min(buffer.len());
                fill(self, &mut buffer[..n])?;
                fresh = self.store(Some((TEMP, fresh)), 0, b"", &buffer[..n], true)?;
                left -= n;
            }
            Ok(fresh)
        })();
        if result.is_err() && !self.failed && f.get(&self.h, STAGING) != 0 {
            self.transaction(|v| v.discard_temp())?;
        }
        result
    }

    pub fn patch(&mut self, path: &[u8], offset: usize, bytes: &[u8]) -> Result<()> {
        let mut cursor = self.open_cursor(path)?;
        self.patch_at(&mut cursor, offset, bytes)
    }

    fn patch_at(&mut self, cursor: &mut FileCursor, offset: usize, bytes: &[u8]) -> Result<()> {
        if bytes.len() > CHUNK || offset > cursor.len || bytes.len() > cursor.len - offset {
            return Err(BAD);
        }
        self.patch_many(cursor, core::iter::once((offset, bytes)))
    }

    pub fn patch_many<'a>(
        &mut self,
        cursor: &mut FileCursor,
        parts: impl Iterator<Item = (usize, &'a [u8])>,
    ) -> Result<()> {
        let f = self.fmt;
        self.writable(cursor.node_id)?;
        self.transaction(|v| {
            v.retire()?;
            for (offset, bytes) in parts {
                if offset > cursor.len || bytes.len() > cursor.len - offset {
                    return Err(BAD);
                }
                let mut pos = offset;
                let mut left = bytes;
                while !left.is_empty() {
                    let n = cursor.chunk(v, pos)?.len().min(left.len());
                    if n == 0 {
                        return Err(BAD);
                    }
                    let (id, block, at) = if pos < f.inline {
                        (cursor.node_id, &mut cursor.node, f.text + pos)
                    } else {
                        (
                            cursor.block_id,
                            &mut cursor.block,
                            f.word + pos - cursor.start,
                        )
                    };
                    block[at..at + n].copy_from_slice(&left[..n]);
                    v.stage(id, *block)?;
                    pos += n;
                    left = &left[n..];
                }
            }
            Ok(())
        })
    }

    pub fn open_cursor(&mut self, path: &[u8]) -> Result<FileCursor> {
        let (node_id, node) = self.file(path)?.unwrap_or((0, [0; 512]));
        Ok(self.cursor(node_id, node))
    }

    fn cursor(&self, node_id: u64, node: Sector) -> FileCursor {
        FileCursor {
            node_id,
            len: long(&node, self.fmt.len) as usize,
            node,
            block: [0; 512],
            block_id: 0,
            start: 0,
            bookmark: (0, 0),
            checkpoints: [(0, 0); CHECKPOINTS],
        }
    }

    pub fn append(&mut self, path: &[u8], data: &[u8]) -> Result<()> {
        let f = self.fmt;
        let old = self.mutable_file(path)?;
        let Some((_, p)) = old else {
            return self.write(path, data);
        };
        let size = long(&p, f.len) as usize;
        let end = size.checked_add(data.len()).ok_or(FULL)?;
        if f.extra(end) - f.extra(size) > f.get(&self.h, f.free) as usize {
            return Err(FULL);
        }
        self.store(old, 0, b"", data, true).map(|_| ())
    }

    // Cursor = the sector containing the last byte already written, or zero
    // while still in the node. Reserving journal space for the node and a
    // released tail makes this work even with no free blocks on disk.
    fn store(
        &mut self,
        mut file: Option<(u64, Sector)>,
        parent: u64,
        s: &[u8],
        data: &[u8],
        append: bool,
    ) -> Result<Sector> {
        let f = self.fmt;
        let mut pos = if append {
            long(&file.as_ref().unwrap().1, f.len) as usize
        } else {
            0
        };
        let mut cursor = if append {
            f.get(&file.as_ref().unwrap().1, f.last)
        } else {
            0
        };
        let start = pos;
        let end = start + data.len();
        loop {
            self.transaction(|v| {
                let (id, mut p) = match file {
                    Some(pair) => pair,
                    None => v.create(parent, s, FILE)?,
                };
                if id == TEMP {
                    f.set(&mut v.h, STAGING, 1);
                }
                let original = long(&p, f.len) as usize;
                if pos < f.inline {
                    let until = end.min(f.inline);
                    p[f.text + pos..f.text + until]
                        .copy_from_slice(&data[pos - start..until - start]);
                    pos = until;
                }
                while pos < end && v.log_len() < TX - 3 {
                    let offset = (pos - f.inline) % f.payload;
                    if offset == 0 {
                        let mut prev = if cursor == 0 { p } else { v.page(cursor)? };
                        let field = if cursor == 0 { f.first } else { 0 };
                        let mut next = f.get(&prev, field);
                        if next == 0 {
                            if pos < original {
                                return Err(BAD);
                            }
                            next = v.allocate()?;
                            f.set(&mut prev, field, next);
                            if cursor == 0 {
                                p = prev;
                            } else {
                                v.stage(cursor, prev)?;
                            }
                            v.stage(next, [0; 512])?;
                        }
                        cursor = next;
                    }
                    let mut block = v.page(cursor)?;
                    let n = (f.payload - offset).min(end - pos);
                    block[f.word + offset..f.word + offset + n]
                        .copy_from_slice(&data[pos - start..pos - start + n]);
                    v.stage(cursor, block)?;
                    pos += n;
                }
                if pos == end && f.extra(pos) < f.extra(original) {
                    let tail = if cursor == 0 {
                        let first = f.get(&p, f.first);
                        f.set(&mut p, f.first, 0);
                        first
                    } else {
                        let mut last = v.page(cursor)?;
                        let first = f.get(&last, 0);
                        f.set(&mut last, 0, 0);
                        v.stage(cursor, last)?;
                        first
                    };
                    v.release(tail, f.get(&p, f.last), f.extra(original) - f.extra(pos))?;
                }
                if pos == end || pos >= original {
                    put_long(&mut p, f.len, pos as u64);
                    f.set(&mut p, f.last, cursor);
                }
                if id != TEMP && f.get(&p, 0) == FILE && p[f.name] != 0 {
                    if v.retiring != 0 && pos != end {
                        return Err(FULL);
                    }
                    v.retire()?;
                }
                v.stage(id, p)?;
                file = Some((id, p));
                Ok(())
            })?;
            if pos == end {
                return Ok(file.unwrap().1);
            }
        }
    }
}

// Keep one sector and a ring of recent block addresses, so moving back
// a few pages doesn't require chasing the entire chain from its head.
const CHECKPOINTS: usize = 128;
const STRIDE: usize = 16;
pub struct FileCursor {
    pub(crate) node_id: u64,
    node: Sector,
    block_id: u64,
    block: Sector,
    start: usize,
    bookmark: (usize, u64),
    checkpoints: [(usize, u64); CHECKPOINTS],
    pub len: usize,
}
impl FileCursor {
    // Keep a forward seek's origin beyond the checkpoint ring. A filter
    // replaying successive long lines need not restart at block zero.
    pub fn remember(&mut self) {
        self.bookmark = (self.start, self.block_id);
    }
    pub fn chunk<D: Blocks>(&mut self, vol: &mut Volume<D>, pos: usize) -> Result<&[u8]> {
        let f = vol.fmt;
        if pos >= self.len {
            return Err(BAD);
        }
        if pos < f.inline {
            return Ok(&self.node[f.text + pos..f.text + self.len.min(f.inline)]);
        }
        let start = f.inline + (pos - f.inline) / f.payload * f.payload;
        let last = f.inline + (self.len - f.inline - 1) / f.payload * f.payload;
        if start == last && self.block_id != f.get(&self.node, f.last) {
            let id = f.get(&self.node, f.last);
            self.block = vol.page(id)?;
            self.block_id = id;
            self.start = start;
        }
        if self.block_id == 0 || self.start > start {
            let (at, id) = self
                .checkpoints
                .iter()
                .copied()
                .chain(core::iter::once(self.bookmark))
                .filter(|&(at, _)| at != 0 && at <= start)
                .max_by_key(|&(at, _)| at)
                .unwrap_or((f.inline, f.get(&self.node, f.first)));
            self.block = vol.page(id)?;
            self.block_id = id;
            self.start = at;
        }
        while self.start < start {
            let id = f.get(&self.block, 0);
            self.block = vol.page(id)?;
            self.block_id = id;
            self.start += f.payload;
            let index = (self.start - f.inline) / f.payload;
            if index.is_multiple_of(STRIDE) {
                self.checkpoints[(index / STRIDE) % CHECKPOINTS] = (self.start, id);
            }
        }
        if (start == last) != (f.get(&self.block, 0) == 0) {
            return Err(BAD);
        }
        Ok(&self.block[f.word + pos - start..f.word + (self.len - start).min(f.payload)])
    }
}
