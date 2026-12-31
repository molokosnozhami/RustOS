//! Pure range and frame bookkeeping. No pointer dereferences or heap required.
pub type Result<T> = core::result::Result<T, &'static str>;
pub const PAGE: usize = 4096;
pub const LOW: usize = 0x100000;
pub const END: usize = 1 << 32;
pub const OOM: &str = "out of memory";
pub const BAD_MAP: &str = "invalid or incomplete E820 map";
const INVALID: &str = "invalid frame range or owner";
const HOLE: u32 = 0;
const FREE: u32 = 1;
const META: u32 = 2;
pub const TABLE: u32 = 3;
pub const HEAP: u32 = 4;
pub const DMA: u32 = 5;
pub const KERNEL: u32 = 6;
#[cfg(test)]
pub const TEST: u32 = KERNEL;
const TAIL: u32 = 1 << 31;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Phys(pub usize);

#[derive(Clone, Copy, Default)]
pub struct Region {
    pub base: u64,
    pub length: u64,
    pub kind: u32,
}

#[derive(Clone, Copy, Default)]
pub struct Info {
    pub usable: u64,
    pub high: u64,
    pub low: u64,
    pub partial: u64,
    pub low_top: u64,
    pub boot_covered: bool,
    pub frames: usize,
    pub managed: usize,
    pub metadata: usize,
    pub meta_pages: usize,
}

#[derive(Clone, Copy, Default, Debug, PartialEq)]
struct Span {
    start: usize,
    end: usize,
}
pub struct Map {
    pub info: Info,
    spans: [Span; 130],
    count: usize,
}

impl Map {
    // Sweep endpoints of the unordered map. Merge adjacent good bytes before
    // rounding inwards; one reserved byte excludes the whole physical page.
    pub fn parse(regions: &[Region]) -> Result<Self> {
        if regions.is_empty() || regions.len() > 129 {
            return Err(BAD_MAP);
        }
        for r in regions {
            if r.base.checked_add(r.length).is_none() || (r.kind == 0 && r.length > 0) {
                return Err(BAD_MAP);
            }
        }
        let mut map = Self {
            info: Info::default(),
            spans: [Span::default(); 130],
            count: 0,
        };
        let mut pos = 0;
        let mut start = None;
        loop {
            let mut good = false;
            let mut reserved = false;
            let mut next = None;
            for r in regions {
                let end = r.base + r.length;
                if r.length == 0 || end <= pos {
                    continue;
                }
                let edge = if r.base > pos {
                    r.base
                } else {
                    if r.kind == 1 {
                        good = true;
                    } else {
                        reserved = true;
                    }
                    end
                };
                next = Some(edge.min(next.unwrap_or(u64::MAX)));
            }
            if good && !reserved {
                start.get_or_insert(pos);
            } else if let Some(b) = start.take() {
                map.add(b, pos)?;
            }
            if let Some(n) = next {
                pos = n;
            } else {
                break;
            }
        }
        if map.info.frames == 0 {
            return Err(BAD_MAP);
        }
        map.place_metadata()?;
        Ok(map)
    }
    // The static kernel starts at LOW, before any allocator metadata.
    pub fn kernel_limit(&self) -> Result<usize> {
        let span = self.spans[0];
        if span.start != LOW / PAGE {
            return Err("no contiguous RAM at kernel base");
        }
        Ok(span.end * PAGE)
    }
    pub fn reserve_kernel(&mut self, end: usize) -> Result<()> {
        if end <= LOW || !end.is_multiple_of(PAGE) || end > self.kernel_limit()? {
            return Err("kernel outside usable RAM");
        }
        self.spans[0].start = end / PAGE;
        self.info.managed -= (end - LOW) / PAGE;
        self.place_metadata()
    }
    fn place_metadata(&mut self) -> Result<()> {
        let pages = (self.info.frames * size_of::<u32>()).div_ceil(PAGE);
        let zone = self.spans[..self.count]
            .iter()
            .find(|r| r.end - r.start >= pages)
            .ok_or(OOM)?;
        if self.info.managed <= pages {
            return Err(OOM);
        }
        self.info.metadata = zone.start * PAGE;
        self.info.meta_pages = pages;
        Ok(())
    }
    fn add(&mut self, base: u64, end: u64) -> Result<()> {
        let i = &mut self.info;
        if base < END as u64 {
            i.low_top = end.min(END as u64);
        }
        i.boot_covered |= base <= 0x5000 && end >= 0x96000;
        i.usable += end - base;
        i.high += end.saturating_sub(base.max(END as u64));
        i.low += end.min(LOW as u64) - base.min(LOW as u64);
        let a = base.clamp(LOW as u64, END as u64) as usize;
        let b = end.clamp(LOW as u64, END as u64) as usize;
        let first = a.div_ceil(PAGE);
        let last = b / PAGE;
        let count = last.saturating_sub(first);
        i.partial += (b - a - count * PAGE) as u64;
        if count > 0 {
            *self.spans.get_mut(self.count).ok_or(BAD_MAP)? = Span {
                start: first,
                end: last,
            };
            self.count += 1;
            i.managed += count;
            i.frames = last;
        }
        Ok(())
    }
    pub fn build<'a>(&self, tags: &'a mut [u32]) -> Result<Pool<'a>> {
        let i = self.info;
        if tags.len() != i.frames {
            return Err(INVALID);
        }
        tags.fill(HOLE);
        for span in &self.spans[..self.count] {
            tags[span.start..span.end].fill(FREE);
        }
        let first = i.metadata / PAGE;
        tags[first..first + i.meta_pages].fill(META);
        let free = i.managed - i.meta_pages;
        Ok(Pool {
            tags,
            info: i,
            free,
            peak: i.meta_pages,
            tables: 0,
            heap: 0,
            floor: 0,
            hint: LOW / PAGE,
        })
    }
}

pub struct Pool<'a> {
    tags: &'a mut [u32],
    pub info: Info,
    pub free: usize,
    pub peak: usize,
    pub tables: usize,
    pub heap: usize,
    pub floor: usize,
    hint: usize,
}
impl Pool<'_> {
    // Called before installing the first kernel tables. The seed occupies
    // ordinary RAM but is not available for allocation during the session.
    #[allow(dead_code)]
    pub fn pin_seed(&mut self, start: usize, len: usize) -> Result<()> {
        let tags = self
            .tags
            .get_mut(start / PAGE..(start + len) / PAGE)
            .ok_or(BAD_MAP)?;
        if tags.is_empty() || tags.iter().any(|&v| v != FREE) {
            return Err(BAD_MAP);
        }
        tags[0] = KERNEL;
        tags[1..].fill(TAIL | KERNEL);
        self.free -= tags.len();
        self.peak += tags.len();
        Ok(())
    }
    #[cfg(not(test))]
    pub(super) fn heap_head(&self, addr: usize) -> bool {
        addr.is_multiple_of(PAGE) && self.tags.get(addr / PAGE) == Some(&HEAP)
    }
    pub fn ram(&self, frame: usize) -> bool {
        self.tags.get(frame).is_some_and(|&v| v != HOLE)
    }
    pub fn take(
        &mut self,
        pages: usize,
        align: usize,
        end_exclusive: usize,
        owner: u32,
    ) -> Result<Phys> {
        self.take_above(pages, align, LOW, end_exclusive, owner)
    }
    pub(crate) fn take_above(
        &mut self,
        pages: usize,
        align: usize,
        min: usize,
        end_exclusive: usize,
        owner: u32,
    ) -> Result<Phys> {
        if pages == 0 || !align.is_power_of_two() || !(TABLE..TAIL).contains(&owner) {
            return Err(INVALID);
        }
        if pages > self.free.saturating_sub(self.floor) {
            return Err(OOM);
        }
        let end = self.tags.len().min(end_exclusive / PAGE);
        let last = end.checked_sub(pages).ok_or(OOM)?;
        // The second pass may extend past hint for a run straddling it.
        for (start, max_start) in [(self.hint, last), (LOW / PAGE, last.min(self.hint - 1))] {
            let mut p = start.max(min.div_ceil(PAGE));
            while let Some(at) = p.checked_next_multiple_of(align) {
                if at > max_start {
                    break;
                }
                let range = &mut self.tags[at..at + pages];
                if let Some(n) = range.iter().position(|t| *t != FREE) {
                    p = at + n + 1;
                    continue;
                }
                range[0] = owner;
                range[1..].fill(TAIL | owner);
                self.free -= pages;
                self.peak = self.peak.max(self.info.managed - self.free);
                self.hint = at + pages;
                if owner == TABLE {
                    self.tables += pages;
                }
                if owner == HEAP {
                    self.heap += pages;
                }
                return Ok(Phys(at * PAGE));
            }
        }
        Err(OOM)
    }
    pub fn release(&mut self, phys: Phys, pages: usize, owner: u32) -> Result<()> {
        let at = phys.0 / PAGE;
        let end = at.checked_add(pages).ok_or(INVALID)?;
        if !phys.0.is_multiple_of(PAGE)
            || pages == 0
            || !(TABLE..TAIL).contains(&owner)
            || end > self.tags.len()
            || self.tags[at] != owner
            || self.tags[at + 1..end].iter().any(|&v| v != (TAIL | owner))
            || self.tags.get(end).is_some_and(|x| x & TAIL != 0)
        {
            return Err(INVALID);
        }
        self.tags[at..end].fill(FREE);
        self.free += pages;
        self.hint = self.hint.min(at);
        if owner == TABLE {
            self.tables -= pages;
        }
        if owner == HEAP {
            self.heap -= pages;
        }
        Ok(())
    }
    pub fn check(&self) -> Result<()> {
        let (mut prev, mut free, mut tables, mut heap, mut managed, mut meta) = (0, 0, 0, 0, 0, 0);
        for &t in self.tags.iter() {
            let owner = t & !TAIL;
            if t & TAIL != 0 && (prev != owner || owner < TABLE) {
                return Err(INVALID);
            }
            if t != HOLE {
                managed += 1;
            }
            match owner {
                FREE => free += 1,
                META => meta += 1,
                TABLE => tables += 1,
                HEAP => heap += 1,
                _ => {}
            }
            prev = owner;
        }
        if (free, tables, heap, managed, meta)
            != (
                self.free,
                self.tables,
                self.heap,
                self.info.managed,
                self.info.meta_pages,
            )
        {
            return Err(INVALID);
        }
        Ok(())
    }
}
#[cfg(test)]
#[path = "frames_tests.rs"]
mod tests;
