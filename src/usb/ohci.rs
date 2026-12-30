//! OHCI 1.0, polling on the BSP. One synchronous control/bulk queue,
//! one interrupt ED per root port. The HCCA and all TDs are permanently
//! pinned; resetting the entire schedule is our cancellation barrier.
use crate::{
    fs::Result,
    idle,
    memory::{self, Pages},
    pci,
};
use core::{
    ptr::{read_volatile, write_volatile},
    sync::atomic::{fence, Ordering},
};

pub const PORTS: usize = 15;
use super::host::{delay, Pipe, BYTES};
const OP: u32 = 0x80;
const SKIP: u32 = 1 << 14;
const IN: u32 = 2 << 19;
const OUT: u32 = 1 << 19;
const DATA0: u32 = 2 << 24;
const DATA1: u32 = 3 << 24;
const LOST: &str = "USB unplugged; request cancelled";
const FAILED: &str = "OHCI transfer error";

impl Pipe {
    fn flags(self) -> u32 {
        self.address as u32
            | (((self.endpoint & 15) as u32) << 7)
            | ((self.slow as u32) << 13)
            | ((self.mps as u32) << 16)
    }
}
pub struct Host {
    _arena: Pages,
    base: usize,
    dma: usize,
    pub ports: usize,
    pub online: bool,
    pub pending: u16,
    pub completed: usize,
    done: u16,
    last_td: usize,
    periodic: bool,
}
fn get(at: usize) -> u32 {
    unsafe { read_volatile(at as *const u32) }
}
fn set(at: usize, value: u32) {
    unsafe { write_volatile(at as *mut u32, value) }
}
fn td(at: usize, flags: u32, buf: usize, size: usize) {
    set(at, 0xf0000000 | flags);
    set(at + 4, if size == 0 { 0 } else { buf as u32 });
    set(at + 8, (at + 16) as u32);
    set(
        at + 12,
        if size == 0 {
            0
        } else {
            (buf + size - 1) as u32
        },
    );
}
fn transferred(at: usize, buf: usize, n: usize) -> Result<usize> {
    if get(at) >> 28 != 0 {
        return Err(FAILED);
    }
    let curr = get(at + 4) as usize;
    if curr == 0 {
        Ok(n)
    } else if (buf..=buf + n).contains(&curr) {
        Ok(curr - buf)
    } else {
        Err("invalid OHCI residual")
    }
}

impl Host {
    fn r(&self, reg: usize) -> u32 {
        get(self.base + reg)
    }
    fn w(&self, reg: usize, value: u32) {
        set(self.base + reg, value)
    }
    fn ed(&self, p: usize) -> usize {
        self.dma + 256 + p * 128
    }
    pub fn port(&self, p: usize) -> u32 {
        self.r(0x54 + (p - 1) * 4)
    }
    fn port_set(&self, p: usize, v: u32) {
        self.w(0x54 + (p - 1) * 4, v)
    }
    pub fn changed(&self) -> bool {
        (1..=self.ports).any(|p| self.port(p) & 0x10000 != 0)
    }
    fn wait(&self, reg: usize, mask: u32, timeout: u64) -> Result<()> {
        let start = idle::now();
        while self.r(reg) & mask != 0 {
            if idle::now() - start >= timeout {
                return Err("OHCI ownership/reset timeout");
            }
            core::hint::spin_loop();
        }
        Ok(())
    }
    pub fn new(dev: pci::Device) -> Result<Self> {
        let bar = dev.read32(0x10);
        if bar & 4095 != 0 || bar == 0 {
            return Err("invalid OHCI BAR");
        }
        memory::paging::map_device(bar as usize, 4096)?;
        let dma = Pages::dma(3, 1, 1usize << 32)?;
        let h = Self {
            base: bar as usize,
            dma: dma.physical().0,
            _arena: dma,
            ports: 0,
            online: false,
            pending: 0,
            completed: 0,
            done: 0,
            last_td: 0,
            periodic: false,
        };
        dev.enable_memory_and_bus_mastering();
        if h.r(0) & 255 != 0x10 {
            return Err("unsupported OHCI revision");
        }
        if h.r(4) & 0x100 != 0 {
            h.w(8, 8);
            h.wait(4, 0x100, 51)?;
        }
        Ok(h)
    }
    pub fn halt(&mut self) -> Result<()> {
        self.online = false;
        self.w(0x14, u32::MAX);
        self.w(4, 0);
        self.w(8, 1);
        self.wait(8, 1, 10)?;
        self.pending = 0;
        self.done = 0;
        self.periodic = false;
        Ok(())
    }
    pub fn reset(&mut self) -> Result<()> {
        self.halt()?;
        self.w(4, 0);
        delay(3);
        unsafe { core::ptr::write_bytes(self.dma as *mut u8, 0, 12288) }
        self.w(0x18, self.dma as u32);
        self.w(0x20, 0);
        self.w(0x28, 0);
        let fi = 11999;
        self.w(
            0x34,
            ((!self.r(0x34)) & 0x80000000) | (((fi - 210) * 6 / 7) << 16) | fi,
        );
        self.w(0x40, fi * 9 / 10);
        self.w(0x44, 0x628);
        self.w(0x0c, u32::MAX);
        self.w(4, OP);
        self.ports = (self.r(0x48) & 255) as usize;
        if !(1..=PORTS).contains(&self.ports) {
            self.ports = 0;
            self.halt()?;
            return Err("invalid OHCI root hub");
        }
        self.w(0x50, 1 << 16);
        for p in 1..=self.ports {
            self.port_set(p, 1 << 8);
        }
        delay(11 + ((self.r(0x48) >> 24) as u64) / 5);
        for p in 1..=self.ports {
            self.port_set(p, 0x1f0000)
        }
        self.online = true;
        Ok(())
    }
    pub fn reset_port(&self, p: usize) -> Result<bool> {
        self.port_set(p, 1 << 4);
        let start = idle::now();
        while self.port(p) & (1 << 20) == 0 {
            if self.port(p) & 1 == 0 {
                return Err(LOST);
            }
            if idle::now() - start > 25 {
                return Err("USB port reset timeout");
            }
        }
        self.port_set(p, 0x120000);
        delay(2);
        if self.port(p) & 3 != 3 {
            return Err("USB port not enabled");
        }
        Ok(self.port(p) & 512 != 0)
    }
    pub fn disable(&self, p: usize) {
        self.port_set(p, 1)
    }
    // Acknowledge WDH only after walking the controller's reversed list.
    // TD memory is reusable once ownership has passed through HCCA.DoneHead.
    pub fn reap(&mut self) -> Result<()> {
        let status = self.r(12);
        if status & 16 != 0 {
            return Err("OHCI fatal DMA error");
        }
        if status & 2 == 0 {
            return Ok(());
        }
        fence(Ordering::Acquire);
        let mut t = (get(self.dma + 0x84) & !15) as usize;
        let mut budget = PORTS + 3;
        while t != 0 {
            if budget == 0 || !(self.ed(0)..self.ed(self.ports + 1)).contains(&t) {
                return Err("invalid OHCI done list");
            }
            budget -= 1;
            let p = (t - self.ed(0)) / 128;
            if !matches!(t - self.ed(p), 16 | 32 | 48) {
                return Err(FAILED);
            }
            if p != 0 || t == self.last_td {
                self.done |= 1 << p;
            }
            self.completed += 1;
            t = (get(t + 8) & !15) as usize;
        }
        set(self.dma + 0x84, 0);
        fence(Ordering::Release);
        self.w(12, 2);
        Ok(())
    }
    fn control_flags(&self) -> u32 {
        OP | if self.periodic { 4 } else { 0 }
    }
    fn submit(
        &mut self,
        p: usize,
        pipe: Pipe,
        setup: Option<[u8; 8]>,
        bytes: &mut [u8],
        input: bool,
    ) -> Result<usize> {
        if bytes.len() > BYTES || !self.online {
            return Err("invalid USB request");
        }
        if self.port(p) & 0x10003 != 3 {
            return Err(LOST);
        }
        let ed = self.ed(0);
        let buf = self.dma + 4096;
        let mut at = ed + 16;
        let control = setup.is_some();
        if let Some(packet) = setup {
            unsafe { ((ed + 96) as *mut [u8; 8]).write_volatile(packet) }
            td(at, DATA0 | (7 << 21), ed + 96, 8);
            at += 16;
        }
        let data_td = at;
        if !bytes.is_empty() {
            if !input {
                unsafe {
                    core::ptr::copy_nonoverlapping(bytes.as_ptr(), buf as *mut u8, bytes.len())
                }
            }
            let dir = if input { IN | 1 << 18 } else { OUT };
            td(
                at,
                dir | if control { DATA1 | (7 << 21) } else { 0 },
                buf,
                bytes.len(),
            );
            at += 16;
        }
        if control {
            td(at, DATA1 | if input { OUT } else { IN }, 0, 0);
            at += 16;
        }
        set(ed, pipe.flags());
        set(ed + 4, at as u32);
        set(ed + 8, (ed + 16) as u32 | pipe.carry);
        set(ed + 12, 0);
        self.last_td = at - 16;
        self.done &= !1;
        self.pending |= 1;
        let (head, flag, filled) = if control {
            (0x20, 16, 2)
        } else {
            (0x28, 32, 4)
        };
        fence(Ordering::Release);
        self.w(head + 4, 0);
        self.w(head, ed as u32);
        self.w(4, self.control_flags() | flag);
        self.w(8, filled);
        let start = idle::now();
        loop {
            self.reap()?;
            super::protocol::active(self.port(p), idle::now() - start)?;
            let cursor = get(ed + 8);
            if cursor & 1 != 0 {
                return Err(FAILED);
            }
            if self.done & 1 != 0 && cursor & !15 == at as u32 && get(at - 16) >> 28 == 0 {
                break;
            }
            core::hint::spin_loop()
        }
        self.w(4, self.control_flags());
        self.w(head, 0);
        self.pending &= !1;
        if bytes.is_empty() {
            return Ok(0);
        }
        let got = transferred(data_td, buf, bytes.len())?;
        if input {
            unsafe { core::ptr::copy_nonoverlapping(buf as *const u8, bytes.as_mut_ptr(), got) }
        }
        Ok(got)
    }
    pub fn control(
        &mut self,
        p: usize,
        pipe: Pipe,
        setup: [u8; 8],
        data: &mut [u8],
    ) -> Result<usize> {
        self.submit(p, pipe, Some(setup), data, setup[0] & 128 != 0)
    }
    pub fn bulk(&mut self, p: usize, pipe: &mut Pipe, data: &mut [u8]) -> Result<usize> {
        let got = self.submit(p, *pipe, None, data, pipe.endpoint & 128 != 0)?;
        pipe.carry = get(self.ed(0) + 8) & 2;
        Ok(got)
    }
    // Root-port interrupt endpoints form a power-of-two polling tree.
    // The halted tail TD becomes the next live TD only after publication.
    fn arm(&mut self, p: usize) {
        let e = self.ed(p);
        let at = get(e + 4) as usize;
        let next = if at == e + 16 { e + 32 } else { e + 16 };
        td(at, IN | 1 << 18, e + 96, 8);
        set(at + 8, next as u32);
        fence(Ordering::Release);
        set(e + 4, next as u32);
        self.pending |= 1 << p;
    }
    pub fn periodic(&mut self, p: usize, pipe: Pipe, interval: u8) {
        let ed = self.ed(p);
        let step = (interval.clamp(1, 32) as usize).next_power_of_two();
        set(ed, pipe.flags());
        set(ed + 4, (ed + 16) as u32);
        set(ed + 8, (ed + 16) as u32);
        set(ed + 12, get(self.dma));
        for i in (0..32).step_by(step) {
            set(self.dma + i * 4, ed as u32);
        }
        self.arm(p);
    }
    pub fn enable_periodic(&mut self) {
        fence(Ordering::Release);
        self.periodic = get(self.dma) != 0;
        self.w(4, self.control_flags());
    }
    pub fn interrupt(&mut self, p: usize, report: &mut [u8; 8]) -> Result<usize> {
        if self.done & (1 << p) == 0 {
            return Ok(0);
        }
        self.done &= !(1 << p);
        self.pending &= !(1 << p);
        let ed = self.ed(p);
        let at = if get(ed + 4) as usize == ed + 16 {
            ed + 32
        } else {
            ed + 16
        };
        if get(ed + 8) & 1 != 0 {
            set(ed, SKIP);
            return Err(FAILED);
        }
        let n = transferred(at, ed + 96, 8)?;
        *report = unsafe { ((ed + 96) as *const [u8; 8]).read_volatile() };
        self.arm(p);
        Ok(n)
    }
}
