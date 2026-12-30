//! UHCI 1.1: 1024 aligned frame pointers, periodic interrupt QHs and
//! one shared control/bulk QH. Each TD describes exactly one USB packet.
use super::host::{delay, get, set, wait, Pipe, Speed, BYTES, LOST};
use crate::{
    fs::Result,
    idle,
    machine::{inw, outl, outw},
    memory::Pages,
    pci,
};
use core::sync::atomic::{fence, Ordering::*};
pub const PAGES: usize = 4;
const ACTIVE: u32 = 1 << 23;
const IN: u32 = 0x69;
const OUT: u32 = 0xe1;
const SETUP: u32 = 0x2d;
const END: u32 = 1;
pub struct Host {
    _arena: Pages,
    io: u16,
    dma: usize,
    pub ports: usize,
    pub online: bool,
    pub pending: u16,
    pub completed: usize,
    hid: [Pipe; 3],
}
fn packet(td: usize, pipe: Pipe, pid: u32, data: usize, len: usize, next: u32) {
    let token = pid
        | ((pipe.address as u32) << 8)
        | (((pipe.endpoint & 15) as u32) << 15)
        | (pipe.carry << 19)
        | (((len.wrapping_sub(1) & 2047) as u32) << 21);
    set(td, next);
    set(
        td + 4,
        ACTIVE
            | (3 << 27)
            | ((pipe.slow as u32) << 26)
            | 2047
            | if pid == IN && next != END { 1 << 29 } else { 0 },
    );
    set(td + 8, token);
    set(td + 12, data as u32);
}
fn actual(status: u32) -> Result<usize> {
    if status & 0x7e0000 != 0 {
        return Err("UHCI packet error");
    }
    Ok(((status + 1) & 2047) as usize)
}
impl Host {
    pub fn new(dev: pci::Device) -> Result<Self> {
        let bar = dev.read32(0x20);
        if bar & 1 == 0 || !(0x20..=0xffff).contains(&bar) {
            return Err("invalid UHCI I/O BAR");
        }
        let pages = Pages::dma(PAGES, 1, 1usize << 32)?;
        // Disable legacy keyboard SMI routing before starting the schedule.
        dev.write32(0xc0, 0x8f00);
        dev.write32(4, (dev.read32(4) & 0xffff) | 5);
        let dma = pages.physical().0;
        Ok(Self {
            _arena: pages,
            io: (bar & !31) as u16,
            dma,
            ports: 2,
            online: false,
            pending: 0,
            completed: 0,
            hid: [Pipe::default(); 3],
        })
    }
    fn r(&self, n: u16) -> u16 {
        unsafe { inw(self.io + n) }
    }
    fn w(&self, n: u16, v: u16) {
        unsafe { outw(self.io + n, v) }
    }
    fn qh(&self, p: usize) -> usize {
        self.dma + 4096 + 64 * p
    }
    pub fn port(&self, p: usize) -> u16 {
        self.r(14 + 2 * p as u16)
    }
    fn port_set(&self, p: usize, v: u16) {
        self.w(14 + 2 * p as u16, v)
    }
    pub fn disable(&self, p: usize) {
        self.port_set(p, 0)
    }
    pub fn changed(&self) -> bool {
        (1..=self.ports).any(|p| self.port(p) & 2 != 0)
    }
    pub fn halt(&mut self) -> Result<()> {
        self.online = false;
        self.w(4, 0);
        self.w(0, 0);
        wait(|| self.r(2) & 32 != 0, "UHCI halt timeout")?;
        self.w(0, 2);
        wait(|| self.r(0) & 2 == 0, "UHCI reset timeout")?;
        self.pending = 0;
        Ok(())
    }
    pub fn reset(&mut self) -> Result<()> {
        self.halt()?;
        unsafe { core::ptr::write_bytes(self.dma as *mut u8, 0, PAGES * 4096) }
        for i in 0..1024 {
            set(self.dma + i * 4, self.qh(0) as u32 | 2)
        }
        set(self.qh(0), END);
        set(self.qh(0) + 4, END);
        self.w(6, 0);
        unsafe { outl(self.io + 8, self.dma as u32) }
        self.w(2, 31);
        for p in 1..=self.ports {
            self.port_set(p, 10)
        }
        fence(Release);
        self.w(0, 0xc1);
        delay(2);
        self.reap()?;
        self.online = true;
        Ok(())
    }
    pub fn reset_port(&self, p: usize) -> Result<Speed> {
        self.port_set(p, 512);
        delay(6);
        self.port_set(p, 0);
        delay(1);
        self.port_set(p, 14);
        delay(1);
        let s = self.port(p);
        if s & 5 != 5 {
            return Err("UHCI port not enabled");
        }
        Ok(if s & 256 != 0 {
            Speed::Low
        } else {
            Speed::Full
        })
    }
    pub fn reap(&self) -> Result<()> {
        if self.r(2) & 0x38 != 0 {
            Err("UHCI controller halted")
        } else {
            Ok(())
        }
    }
    fn transfer(&mut self, p: usize, pipe: &mut Pipe, pid: u32, data: &mut [u8]) -> Result<usize> {
        let size = pipe.mps as usize;
        if !self.online || data.len() > BYTES || size == 0 {
            return Err("invalid UHCI transfer");
        }
        let buf = self.dma + 8192;
        if pid != IN {
            unsafe { core::ptr::copy_nonoverlapping(data.as_ptr(), buf as *mut u8, data.len()) }
        }
        let mut done = 0;
        let mut n = data.len().div_ceil(size).max(1);
        while n != 0 {
            let count = n.min(224);
            let first = self.dma + 4608;
            let mut toggle = *pipe;
            for i in 0..count {
                let td = first + 16 * i;
                let pos = done + i * size;
                let next = if i + 1 == count {
                    END
                } else {
                    (td + 16) as u32 | 4
                };
                packet(td, toggle, pid, buf + pos, size.min(data.len() - pos), next);
                toggle.carry ^= 1;
            }
            if self.port(p) & 7 != 5 {
                return Err(LOST);
            }
            self.pending |= 1;
            fence(Release);
            set(self.qh(0) + 4, first as u32);
            let start = idle::now();
            let mut short = false;
            for i in 0..count {
                let td = first + 16 * i;
                let status = loop {
                    if self.port(p) & 7 != 5 {
                        return Err(LOST);
                    }
                    let s = get(td + 4);
                    if s & ACTIVE == 0 {
                        break s;
                    }
                    if idle::now() - start >= 100 {
                        return Err("UHCI transfer timeout");
                    }
                    self.reap()?;
                    core::hint::spin_loop();
                };
                fence(Acquire);
                let bytes = actual(status)?;
                let expected = size.min(data.len() - done);
                if bytes > expected {
                    return Err("invalid UHCI packet length");
                }
                done += bytes;
                pipe.carry ^= 1;
                self.completed += 1;
                if bytes != expected {
                    // With SPD the short TD is left on the queue head.
                    set(self.qh(0) + 4, END);
                    short = true;
                    break;
                }
            }
            wait(|| get(self.qh(0) + 4) & 1 != 0, "UHCI queue timeout")?;
            self.pending &= !1;
            if short {
                break;
            }
            n -= count;
        }
        if pid == IN {
            unsafe { core::ptr::copy_nonoverlapping(buf as *const u8, data.as_mut_ptr(), done) }
        }
        Ok(done)
    }
    pub fn control(
        &mut self,
        p: usize,
        mut pipe: Pipe,
        mut setup: [u8; 8],
        data: &mut [u8],
    ) -> Result<usize> {
        let input = setup[0] & 128 != 0;
        self.transfer(p, &mut pipe, SETUP, &mut setup)?;
        let n = if data.is_empty() {
            0
        } else {
            self.transfer(p, &mut pipe, if input { IN } else { OUT }, data)?
        };
        pipe.carry = 1;
        self.transfer(p, &mut pipe, if input { OUT } else { IN }, &mut [])?;
        Ok(n)
    }
    pub fn bulk(&mut self, p: usize, pipe: &mut Pipe, data: &mut [u8]) -> Result<usize> {
        self.transfer(
            p,
            pipe,
            if pipe.endpoint & 128 != 0 { IN } else { OUT },
            data,
        )
    }
    fn arm(&mut self, p: usize) {
        let q = self.qh(p);
        packet(q + 16, self.hid[p], IN, q + 32, 8, END);
        fence(Release);
        set(q + 4, (q + 16) as u32);
        self.pending |= 1 << p;
    }
    pub fn periodic(&mut self, p: usize, pipe: Pipe, interval: u8) {
        self.hid[p] = pipe;
        let q = self.qh(p);
        set(q, get(self.dma));
        self.arm(p);
        let step = (interval.clamp(1, 32) as usize).next_power_of_two();
        for i in (0..1024).step_by(step) {
            set(self.dma + 4 * i, q as u32 | 2)
        }
    }
    pub fn enable_periodic(&self) {
        fence(Release)
    }
    pub fn interrupt(&mut self, p: usize, data: &mut [u8; 8]) -> Result<usize> {
        let q = self.qh(p);
        if get(q + 4) & 1 == 0 {
            return Ok(0);
        }
        fence(Acquire);
        let n = actual(get(q + 20))?;
        if n > 8 {
            return Err("invalid UHCI HID packet");
        }
        *data = unsafe { ((q + 32) as *const [u8; 8]).read_volatile() };
        self.hid[p].carry ^= 1;
        self.completed += 1;
        self.arm(p);
        Ok(n)
    }
}
