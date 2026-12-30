//! EHCI high speed: async circular QH for control/bulk, separate
//! periodic interrupt QHs. Low/full speed root ports go to companions.
use super::host::{delay, get, set, wait, Pipe, Speed, BYTES, LOST};
use crate::{fs::Result, idle, memory::Pages, pci};
use core::sync::atomic::{fence, Ordering::*};
pub const PAGES: usize = 5;
const RUN: u32 = 1 | 1 << 16;
const END: u32 = 1;
const ACTIVE: u32 = 128;
const IN: u32 = 1 << 8;
const SETUP: u32 = 2 << 8;
const DATA1: u32 = 1 << 31;
pub fn order(interval: u8) -> u8 {
    interval.saturating_sub(4).min(10)
}
pub struct Host {
    _arena: Pages,
    base: usize,
    dma: usize,
    pub ports: usize,
    pub online: bool,
    pub pending: u16,
    pub completed: usize,
    periodic: u32,
}
fn legacy(dev: pci::Device, mut off: u8) -> Result<()> {
    for _ in 0..48 {
        if off == 0 {
            return Ok(());
        }
        if !(64..=248).contains(&off) || off & 3 != 0 {
            break;
        }
        let cap = dev.read32(off);
        if cap & 255 == 1 {
            dev.write32(off, cap | 1 << 24);
            wait(
                || dev.read32(off) & (1 << 16) == 0,
                "EHCI BIOS ownership timeout",
            )?;
            dev.write32(off + 4, 0);
            return Ok(());
        }
        off = (cap >> 8) as u8;
    }
    Err("invalid EHCI extended capabilities")
}
fn qh(at: usize, pipe: Pipe, next: u32, periodic: bool) {
    set(at, next);
    set(
        at + 4,
        pipe.address as u32
            | (((pipe.endpoint & 15) as u32) << 8)
            | 2 << 12
            | 1 << 14
            | ((!periodic as u32) << 15)
            | ((pipe.mps as u32) << 16),
    );
    set(at + 8, (1 << 30) | periodic as u32);
    set(at + 12, 0);
    set(at + 16, END);
    set(at + 20, END);
    set(at + 24, 0);
}
fn qtd(at: usize, next: u32, token: u32, buf: usize, n: usize) {
    set(at, next);
    set(at + 4, next);
    set(at + 8, ACTIVE | token | 3 << 10 | ((n as u32) << 16));
    set(at + 12, buf as u32);
    set(at + 16, ((buf & !4095) + 4096) as u32);
}
fn count(at: usize, n: usize) -> Result<usize> {
    let s = get(at + 8);
    if s & 0xfc != 0 {
        return Err("EHCI transfer error");
    }
    n.checked_sub(((s >> 16) & 0x7fff) as usize)
        .ok_or("invalid EHCI residual")
}
impl Host {
    pub fn new(dev: pci::Device) -> Result<Self> {
        let (bar, len) = dev.usb_bar()?;
        if len < 0x60 {
            return Err("short EHCI BAR");
        }
        let op = (get(bar) & 255) as usize;
        let ports = (get(bar + 4) & 15) as usize;
        if op < 16 || op & 3 != 0 || ports == 0 || op + 0x44 + ports * 4 > len {
            return Err("invalid EHCI registers");
        }
        legacy(dev, (get(bar + 8) >> 8) as u8)?;
        let pages = Pages::dma(PAGES, 1, 1usize << 32)?;
        let dma = pages.physical().0;
        Ok(Self {
            _arena: pages,
            base: bar + op,
            dma,
            ports,
            online: false,
            pending: 0,
            completed: 0,
            periodic: 0,
        })
    }
    fn r(&self, n: usize) -> u32 {
        get(self.base + n)
    }
    fn w(&self, n: usize, v: u32) {
        set(self.base + n, v)
    }
    pub fn port(&self, p: usize) -> u32 {
        self.r(0x40 + p * 4)
    }
    fn port_set(&self, p: usize, v: u32) {
        self.w(0x40 + p * 4, v)
    }
    pub fn disable(&self, p: usize) {
        self.port_set(p, self.port(p) & !0x2e)
    }
    pub fn changed(&self) -> bool {
        (1..=self.ports).any(|p| self.port(p) & 0x2002 == 2)
    }
    pub fn halt(&mut self) -> Result<()> {
        self.online = false;
        self.w(8, 0);
        self.w(0, 0);
        wait(|| self.r(4) & 4096 != 0, "EHCI halt timeout")?;
        self.w(0, 2);
        wait(|| self.r(0) & 2 == 0, "EHCI reset timeout")?;
        self.pending = 0;
        self.periodic = 0;
        Ok(())
    }
    pub fn reset(&mut self) -> Result<()> {
        self.halt()?;
        unsafe { core::ptr::write_bytes(self.dma as *mut u8, 0, PAGES * 4096) }
        for i in 0..1024 {
            set(self.dma + i * 4, END)
        }
        self.w(0x10, 0);
        self.w(0x14, self.dma as u32);
        self.w(4, 63);
        self.w(0, RUN);
        self.w(0x40, 1);
        for p in 1..=self.ports {
            self.port_set(p, 0x102a)
        }
        delay(11);
        for p in 1..=self.ports {
            self.port_set(p, 0x102a)
        }
        self.reap()?;
        self.online = true;
        Ok(())
    }
    pub fn reset_port(&self, p: usize) -> Result<Speed> {
        if self.port(p) & 0xc00 != 0x400 {
            self.port_set(p, 0x1100);
            delay(6);
            self.port_set(p, 0x1000);
            wait(|| self.port(p) & 256 == 0, "EHCI port reset timeout")?;
            delay(2);
            if self.port(p) & 4 != 0 {
                return Ok(Speed::High);
            }
        }
        self.port_set(p, 0x302a);
        Err("EHCI low/full speed: routed to companion")
    }
    pub fn reap(&self) -> Result<()> {
        if self.r(4) & 0x1010 != 0 {
            Err("EHCI controller halted")
        } else {
            Ok(())
        }
    }
    fn submit(
        &mut self,
        p: usize,
        pipe: &mut Pipe,
        setup: Option<[u8; 8]>,
        bytes: &mut [u8],
    ) -> Result<usize> {
        if !self.online || bytes.len() > BYTES {
            return Err("invalid EHCI request");
        }
        if self.port(p) & 7 != 5 {
            return Err(LOST);
        }
        let q = self.dma + 8192;
        let first = q + 128;
        let data = first + 64;
        let status = data + 64;
        let buf = self.dma + 12288;
        let n = bytes.len();
        let input = setup.map_or(pipe.endpoint & 128 != 0, |s| s[0] & 128 != 0);
        qh(q, *pipe, q as u32 | 2, false);
        if !input {
            unsafe { core::ptr::copy_nonoverlapping(bytes.as_ptr(), buf as *mut u8, n) }
        }
        if let Some(packet) = setup {
            unsafe { ((q + 96) as *mut [u8; 8]).write_volatile(packet) }
            qtd(
                first,
                if n == 0 { status } else { data } as u32,
                SETUP,
                q + 96,
                8,
            );
            qtd(status, END, DATA1 | if input { 0 } else { IN }, 0, 0);
        }
        if n > 0 {
            let toggle = if setup.is_some() { DATA1 } else { pipe.carry };
            qtd(
                data,
                if setup.is_some() { status as u32 } else { END },
                toggle | if input { IN } else { 0 },
                buf,
                n,
            );
        }
        set(q + 16, if setup.is_some() { first } else { data } as u32);
        self.pending |= 1;
        fence(Release);
        self.w(0x18, q as u32);
        self.w(0, RUN | self.periodic | 32);
        let start = idle::now();
        let last = if setup.is_some() { status } else { data };
        loop {
            self.reap()?;
            if self.port(p) & 7 != 5 {
                return Err(LOST);
            }
            if get(q + 24) & 64 != 0 {
                return Err("EHCI queue halted");
            }
            if get(last + 8) & ACTIVE == 0 {
                break;
            }
            if idle::now() - start >= 100 {
                return Err("EHCI transfer timeout");
            }
            core::hint::spin_loop();
        }
        self.w(0, RUN | self.periodic);
        wait(|| self.r(4) & (1 << 15) == 0, "EHCI async stop timeout")?;
        fence(Acquire);
        self.pending &= !1;
        self.completed += 1;
        if setup.is_some() {
            count(first, 8)?;
            count(status, 0)?;
        }
        if n == 0 {
            return Ok(0);
        }
        let got = count(data, n)?;
        if got.div_ceil(pipe.mps as usize) % 2 == 1 {
            pipe.carry ^= DATA1
        }
        if input {
            unsafe { core::ptr::copy_nonoverlapping(buf as *const u8, bytes.as_mut_ptr(), got) }
        }
        Ok(got)
    }
    pub fn control(
        &mut self,
        p: usize,
        mut pipe: Pipe,
        setup: [u8; 8],
        bytes: &mut [u8],
    ) -> Result<usize> {
        self.submit(p, &mut pipe, Some(setup), bytes)
    }
    pub fn bulk(&mut self, p: usize, pipe: &mut Pipe, bytes: &mut [u8]) -> Result<usize> {
        self.submit(p, pipe, None, bytes)
    }
    fn arm(&mut self, q: usize, toggle: u32) {
        qtd(q + 96, END, IN | toggle, q + 160, 8);
        fence(Release);
        set(q + 16, (q + 96) as u32);
    }
    pub fn periodic(&mut self, p: usize, pipe: Pipe, interval: u8) {
        let q = self.dma + 4096 + 192 * p;
        qh(q, pipe, get(self.dma), true);
        self.arm(q, 0);
        let step = 1usize << order(interval);
        for i in (0..1024).step_by(step) {
            set(self.dma + 4 * i, q as u32 | 2)
        }
        self.pending |= 1 << p;
    }
    pub fn enable_periodic(&mut self) {
        if self.pending != 0 {
            self.periodic = 16;
            fence(Release);
            self.w(0, RUN | self.periodic)
        }
    }
    pub fn interrupt(&mut self, p: usize, data: &mut [u8; 8]) -> Result<usize> {
        let q = self.dma + 4096 + 192 * p;
        if get(q + 24) & 64 != 0 {
            return Err("EHCI HID halted");
        }
        if get(q + 104) & ACTIVE != 0 {
            return Ok(0);
        }
        fence(Acquire);
        let n = count(q + 96, 8)?;
        *data = unsafe { ((q + 160) as *const [u8; 8]).read_volatile() };
        self.completed += 1;
        self.arm(q, get(q + 24) & DATA1);
        Ok(n)
    }
}
