//! Bus-independent transport. Controller-specific registers and schedules
//! never escape to the class drivers. Only port numbers are one-based.
use super::{ehci, ohci, uhci, xhci};
use crate::{fs::Result, idle, pci};
use core::ptr::{read_volatile, write_volatile};

pub const BYTES: usize = 8192;
pub const PORTS: usize = 32;
pub const LOST: &str = "USB unplugged; request cancelled";
pub fn delay(ticks: u64) {
    let until = idle::now() + ticks;
    while idle::now() < until {
        unsafe { core::arch::asm!("hlt") }
    }
}
pub fn get(at: usize) -> u32 {
    unsafe { read_volatile(at as *const u32) }
}
pub fn set(at: usize, value: u32) {
    unsafe { write_volatile(at as *mut u32, value) }
}
pub fn wait(mut done: impl FnMut() -> bool, reason: &'static str) -> Result<()> {
    let start = idle::now();
    while !done() {
        if idle::now() - start >= 100 {
            return Err(reason);
        }
        core::hint::spin_loop();
    }
    Ok(())
}
#[derive(Clone, Copy, Default)]
pub struct Pipe {
    pub address: u8,
    pub endpoint: u8,
    pub mps: u16,
    pub slow: bool,
    pub carry: u32,
}
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Speed {
    Low,
    Full,
    High,
    Super,
}
impl Speed {
    pub fn packet(self) -> u16 {
        match self {
            Self::Low | Self::Full => 8,
            Self::High => 64,
            Self::Super => 512,
        }
    }
    pub fn bulk(self, mps: u16) -> bool {
        match self {
            Self::Low => false,
            Self::Full => matches!(mps, 8 | 16 | 32 | 64),
            Self::High => mps == 512,
            Self::Super => mps == 1024,
        }
    }
}
pub enum Host {
    O(ohci::Host),
    U(uhci::Host),
    E(ehci::Host),
    X(xhci::Host),
}
macro_rules! dispatch {
    ($this:expr,$h:ident,$op:expr) => {
        match $this {
            Host::O($h) => $op,
            Host::U($h) => $op,
            Host::E($h) => $op,
            Host::X($h) => $op,
        }
    };
}
impl Host {
    pub fn new(dev: pci::Device) -> Result<Self> {
        Ok(match dev.prog_if {
            0 => Self::U(uhci::Host::new(dev)?),
            16 => Self::O(ohci::Host::new(dev)?),
            32 => Self::E(ehci::Host::new(dev)?),
            48 => Self::X(xhci::Host::new(dev)?),
            _ => return Err("unsupported USB controller"),
        })
    }
    pub fn name(&self) -> &'static str {
        match self {
            Self::O(_) => "OHCI",
            Self::U(_) => "UHCI",
            Self::E(_) => "EHCI",
            Self::X(_) => "xHCI",
        }
    }
    pub fn kib(&self) -> usize {
        match self {
            Self::O(_) => 12,
            Self::U(_) => uhci::PAGES * 4,
            Self::E(_) => ehci::PAGES * 4,
            Self::X(h) => h.kib(),
        }
    }
    pub fn online(&self) -> bool {
        dispatch!(self, h, h.online)
    }
    pub fn ports(&self) -> usize {
        dispatch!(self, h, h.ports)
    }
    pub fn completed(&self) -> usize {
        dispatch!(self, h, h.completed)
    }
    pub fn pending(&self) -> u64 {
        match self {
            Self::O(h) => h.pending.into(),
            Self::U(h) => h.pending.into(),
            Self::E(h) => h.pending.into(),
            Self::X(h) => h.pending,
        }
    }
    pub fn reset(&mut self) -> Result<()> {
        dispatch!(self, h, h.reset())
    }
    pub fn halt(&mut self) -> Result<()> {
        dispatch!(self, h, h.halt())
    }
    pub fn connected(&self, p: usize) -> bool {
        // A routed port belongs to the companion, not to both controllers.
        if let Self::E(h) = self {
            return h.port(p) & 0x2001 == 1;
        }
        dispatch!(self, h, h.port(p) & 1 != 0)
    }
    pub fn changed(&self) -> bool {
        dispatch!(self, h, h.changed())
    }
    pub fn disable(&mut self, p: usize) {
        dispatch!(self, h, h.disable(p))
    }
    pub fn reset_port(&mut self, p: usize) -> Result<Speed> {
        match self {
            Self::O(h) => Ok(if h.reset_port(p)? {
                Speed::Low
            } else {
                Speed::Full
            }),
            Self::U(h) => h.reset_port(p),
            Self::E(h) => h.reset_port(p),
            Self::X(h) => h.reset_port(p),
        }
    }
    pub fn address(&mut self, p: usize, pipe: &mut Pipe) -> Result<()> {
        if let Self::X(h) = self {
            // Address Device is already complete; update EP0 for full speed.
            h.ep0(p, pipe.mps)?;
        } else {
            self.control(p, *pipe, [0, 5, p as u8, 0, 0, 0, 0, 0], &mut [])?;
            delay(1);
        }
        pipe.address = p as u8;
        Ok(())
    }
    pub fn configure(&mut self, p: usize, pipes: &[Pipe], interval: u8) -> Result<()> {
        if let Self::X(h) = self {
            h.configure(p, pipes, interval)?;
        }
        Ok(())
    }
    pub fn control(
        &mut self,
        p: usize,
        pipe: Pipe,
        setup: [u8; 8],
        data: &mut [u8],
    ) -> Result<usize> {
        dispatch!(self, h, h.control(p, pipe, setup, data))
    }
    pub fn bulk(&mut self, p: usize, pipe: &mut Pipe, data: &mut [u8]) -> Result<usize> {
        dispatch!(self, h, h.bulk(p, pipe, data))
    }
    pub fn schedule_order(&self, interval: u8) -> u8 {
        match self {
            Self::E(_) => ehci::order(interval),
            Self::X(_) => 0,
            _ => interval.clamp(1, 32).next_power_of_two().ilog2() as u8,
        }
    }
    pub fn periodic(&mut self, p: usize, pipe: Pipe, interval: u8) {
        dispatch!(self, h, h.periodic(p, pipe, interval))
    }
    pub fn enable_periodic(&mut self) {
        dispatch!(self, h, h.enable_periodic())
    }
    pub fn reap(&mut self) -> Result<()> {
        dispatch!(self, h, h.reap())
    }
    pub fn interrupt(&mut self, p: usize, data: &mut [u8; 8]) -> Result<usize> {
        dispatch!(self, h, h.interrupt(p, data))
    }
}
