//! Intel 82801AA AC'97 PCM-out (QEMU AC97). All port I/O and transfers
//! run in the serialized BSP supervisor, never in the PIT handler or an AP.
//! Descriptor addresses are always kernel-owned DMA32 addresses.
use super::apps::abi::*;
use crate::{inb, inw, outb, outl, outw, memory::{Pages, PAGE}, pci};
use core::sync::atomic::{fence, Ordering};
type Result<T> = core::result::Result<T, u64>;
const SLOTS: usize = 32;
const FRAMES: usize = 2048;
const BYTES: usize = 4;
const CIV: u16 = 4;
const LVI: u16 = 5;
const SR: u16 = 6;
const PICB: u16 = 8;
const CR: u16 = 11;
const DCH: u16 = 1;
const LAST: u16 = 4;

#[derive(Clone, Copy)]
struct Ports {
    mixer: u16,
    po: u16,
}
impl Ports {
    fn find() -> Option<Self> {
        let d = pci::find(|d| (d.vendor_id, d.device_id, d.class, d.subclass)
            == (0x8086, 0x2415, 4, 1))?;
        let port = |offset, mask| {
            let bar = d.read32(offset);
            (bar & mask == 1 && (0x400..0x10000).contains(&bar)).then_some((bar & !3) as u16)
        };
        let mixer = port(0x10, 0xff)?;
        let bus = port(0x14, 0x3f)?;
        if mixer == (bus & !0xff) { return None; }
        d.write32(4, (d.read32(4) & 0xffff) | 5); // I/O + bus master, not W1C status
        let hw = Self { mixer, po: bus + 16 };
        if d.read32(4) & 5 != 5 || unsafe { inw(mixer + 0x2c) } != 48000 {
            return None;
        }
        Some(hw)
    }
    fn stop(self) -> Result<()> {
        unsafe {
            outb(self.po + CR, 0);
            for _ in 0..1024 {
                if inw(self.po + SR) & DCH != 0 {
                    fence(Ordering::Acquire);
                    return Ok(());
                }
            }
        }
        Err(EIO)
    }
    fn reset(self) -> Result<()> {
        self.stop()?;
        unsafe {
            outb(self.po + CR, 2);
            for _ in 0..1024 {
                if inb(self.po + CR) & 2 == 0 { return Ok(()); }
            }
        }
        Err(EIO)
    }
    fn volume(self, pct: u64) {
        let attenuation = ((100 - pct) * 31 / 100) as u16;
        unsafe {
            outw(self.mixer + 0x18, if pct == 0 { 0x8000 } else { attenuation * 0x101 });
            outw(self.mixer + 2, 0);
        }
    }
}

pub(super) struct Device {
    probe: Option<Option<Ports>>,
    stream: Option<Stream>,
    retry: Option<u64>,
}
impl Device {
    pub const fn new() -> Self {
        Self { probe: None, stream: None, retry: None }
    }
    pub fn query(&mut self) -> Result<u64> {
        self.probe.get_or_insert_with(Ports::find).ok_or(ENODEV)?;
        Ok(48000)
    }
    pub fn open(&mut self, pid: u32) -> Result<()> {
        if self.stream.is_some() { return Err(EBUSY); }
        let hw = self.probe.get_or_insert_with(Ports::find).ok_or(ENODEV)?;
        let pages = Pages::dma(1 + SLOTS * FRAMES * BYTES / PAGE, 1, 1usize << 32)
            .map_err(|_| ENOMEM)?;
        hw.reset()?;
        hw.volume(100);
        self.stream = Some(Stream {
            pid, hw, pages, slots: core::array::from_fn(|i| Chunk { id: i as u16, ..Chunk::default() }),
            len: 0, index: 0, played: 0, written: 0, paused: true, running: false, draining: false,
            volume: 100, underruns: 0, overflows: 0, resets: 0,
        });
        Ok(())
    }
    pub fn release(&mut self, pid: u32) -> Result<()> {
        self.owner(pid)?;
        self.retry = None;
        let s = self.stream.take().unwrap();
        if s.hw.reset().is_err() {
            // A device not acknowledging STOP must never see recycled memory.
            self.probe = Some(None);
            core::mem::forget(s);
            return Err(EIO);
        }
        Ok(())
    }
    pub fn owner(&mut self, pid: u32) -> Result<&mut Stream> {
        self.stream.as_mut().filter(|s| s.pid == pid).ok_or(EBADF)
    }
    pub fn ready(&mut self, pid: u32, now: u64) -> Result<bool> {
        let s = self.owner(pid)?;
        s.poll()?;
        let ready = if s.draining { s.len == 0 } else { s.len < SLOTS };
        self.retry = (!ready && !s.paused).then_some(now + 1);
        Ok(ready)
    }
    pub fn wake(&mut self, now: u64) -> Option<u32> {
        if self.retry.is_some_and(|at| now >= at) {
            self.retry = None;
            Some(self.stream.as_ref()?.pid)
        } else { None }
    }
}

#[derive(Clone, Copy, Default)]
struct Chunk {
    id: u16,
    skip: u16,
    left: u32, // stereo frames, not AC97 samples
}

pub(super) struct Stream {
    pid: u32,
    hw: Ports,
    pages: Pages,
    // Logical order, slots[0] = head, index = head's hardware BDL number.
    slots: [Chunk; SLOTS],
    len: usize,
    index: usize,
    played: u64,
    written: u64,
    paused: bool,
    running: bool,
    draining: bool,
    volume: u64,
    underruns: u64,
    overflows: u64,
    resets: u64,
}
impl Stream {
    fn base(&self) -> usize { self.pages.physical().0 }

    fn buffer(&self, id: u16) -> usize {
        self.base() + PAGE + id as usize * FRAMES * BYTES
    }

    fn descriptor(&self, n: usize) -> u8 {
        let i = (self.index + n) % SLOTS;
        let c = self.slots[n];
        // No IOC; BUP=0 selects silence rather than repeating a stale sample.
        let addr = self.buffer(c.id) + c.skip as usize * BYTES;
        let bd = (addr as u64) | ((c.left as u64 * 2) << 32);
        unsafe { ((self.base() + i * 8) as *mut u64).write_volatile(bd); }
        i as u8
    }

    fn publish(&self, n: usize) {
        let last = self.descriptor(n);
        fence(Ordering::Release);
        unsafe { outb(self.hw.po + LVI, last); }
    }

    // Read a coherent CIV/PICB pair. AC97 counts individual 16-bit samples,
    // not bytes. Never infer progress from PIT or submitted bytes alone.
    fn poll(&mut self) -> Result<()> {
        if self.paused || self.len == 0 { return Ok(()); }
        let po = self.hw.po;
        for _ in 0..8 {
            let civ = unsafe { inb(po + CIV) };
            let left = unsafe { inw(po + PICB) } as u32;
            let status = unsafe { inw(po + SR) };
            if civ != unsafe { inb(po + CIV) } { continue; }
            let n = (civ as usize + SLOTS - self.index) % SLOTS;
            let frames = left.div_ceil(2);
            if civ as usize >= SLOTS || n >= self.len || frames > self.slots[n].left {
                return Err(EIO);
            }
            if status & LAST != 0 {
                unsafe { outw(po + SR, LAST) }
                if !self.draining { self.underruns += 1; }
            }
            fence(Ordering::Acquire);
            let current = &mut self.slots[n];
            current.skip += (current.left - frames) as u16;
            current.left = frames;
            let completed = n + usize::from(frames == 0);
            self.slots.rotate_left(completed);
            self.index = (self.index + completed) % SLOTS;
            self.len -= completed;
            self.played = self.written - self.slots[..self.len].iter().map(|c| u64::from(c.left)).sum::<u64>();
            return Ok(());
        }
        Err(EIO)
    }

    pub fn write(&mut self, frames: usize, copy: impl FnOnce(&mut [u8]) -> Result<()>) -> Result<u64> {
        if self.draining { return Err(EPIPE); }
        if frames == 0 { return Ok(0); }
        self.poll()?;
        if self.len == SLOTS {
            self.overflows += 1;
            return Err(EAGAIN);
        }
        let n = frames.min(FRAMES);
        // Rebase after pause independently of the hardware descriptor index.
        // Each free slot keeps its own original buffer even after rotations.
        let addr = self.buffer(self.slots[self.len].id);
        let slot = &mut self.slots[self.len];
        slot.skip = 0;
        let buf = unsafe { core::slice::from_raw_parts_mut(addr as *mut u8, n * BYTES) };
        copy(buf)?;
        slot.left = n as u32;
        self.written += n as u64;
        if !self.paused {
            self.publish(self.len);
            if !self.running {
                self.running = true;
                unsafe { outb(self.hw.po + CR, 1) }
            }
        }
        self.len += 1;
        Ok(n as u64)
    }

    pub fn pause(&mut self, paused: bool) -> Result<()> {
        if paused == self.paused { return Ok(()); }
        if paused {
            self.hw.stop()?;
            self.running = false;
            self.poll()?;
        } else {
            // QEMU fetches PIV on a rising RUN edge. Rebuild the list at 0
            // starting at the first unplayed frame; otherwise resume skips it.
            self.hw.reset()?;
            self.index = 0;
            unsafe { outl(self.hw.po, self.base() as u32) }
            if self.len > 0 {
                for n in 0..self.len - 1 { self.descriptor(n); }
                self.publish(self.len - 1);
                self.running = true;
                unsafe { outb(self.hw.po + CR, 1) }
            }
        }
        self.paused = paused;
        Ok(())
    }
    pub fn reset(&mut self) -> Result<()> {
        self.hw.reset()?;
        self.len = 0;
        self.index = 0;
        self.played = 0;
        self.written = 0;
        self.draining = false;
        self.paused = true;
        self.running = false;
        self.resets += 1;
        Ok(())
    }
    pub fn volume(&mut self, pct: u64) -> Result<()> {
        if pct > 100 { return Err(EINVAL); }
        self.hw.volume(pct);
        self.volume = pct;
        Ok(())
    }
    pub fn drain(&mut self) -> Result<()> {
        self.poll()?;
        self.draining = true;
        Ok(())
    }
    pub fn status(&mut self) -> Result<[u64; 8]> {
        self.poll()?;
        Ok([self.played, self.written - self.played, ((SLOTS - self.len) * FRAMES) as u64,
            self.underruns, self.overflows, self.resets, self.volume, self.paused as u64])
    }
}
