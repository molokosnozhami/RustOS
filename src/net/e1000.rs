//! QEMU e1000 (82540EM), legacy descriptors. The PIC handler acknowledges
//! only our ICR; protocol work and ring ownership changes run in the supervisor.
use crate::{
    inb,
    memory::{paging, Pages},
    outb, pci,
};
use core::{
    ptr::{read_volatile, write_volatile},
    sync::atomic::{fence, AtomicU32, AtomicUsize, Ordering::*},
};
use smoltcp::wire::{Icmpv4Packet, IpProtocol, Ipv4Packet};
use smoltcp::{phy, time::Instant};

const N: usize = 32;
const BUF: usize = 2048;
pub const DMA: usize = 4096 + 2 * N * BUF;
static IRQ: AtomicUsize = AtomicUsize::new(0);
static CAUSE: AtomicU32 = AtomicU32::new(0);
static OVER: AtomicU32 = AtomicU32::new(0);
fn read(base: usize, reg: usize) -> u32 {
    unsafe { read_volatile((base + reg) as *const u32) }
}
fn write(base: usize, reg: usize, value: u32) {
    unsafe { write_volatile((base + reg) as *mut u32, value) }
}
pub fn irq(line: u8) {
    let v = IRQ.load(Acquire);
    if v != 0 && v as u8 == line {
        let c = read(v & !255, 0xc0);
        if c != 0 {
            CAUSE.fetch_or(c, Release);
        }
    }
}
pub fn irq_pending() -> bool {
    CAUSE.load(Acquire) != 0
}
pub fn pending() -> bool {
    let c = CAUSE.swap(0, AcqRel);
    if c & 64 != 0 {
        OVER.fetch_add(1, Relaxed);
    }
    c != 0
}
pub struct Card {
    _dma: Pages,
    base: usize,
    pub mac: [u8; 6],
    pub rx: Ring,
    pub tx: Ring,
    pub budget: u8,
}
pub struct Ring {
    at: usize,
    desc: usize,
    buffers: usize,
    tail: usize,
    pub packets: u64,
    pub bytes: u64,
    pub bad: u64,
    pub icmp_errors: u64,
    pub last_icmp: u64,
}
impl Ring {
    fn new(desc: usize, buffers: usize, base: usize, reg: usize, tx: bool) -> Self {
        for i in 0..N {
            unsafe {
                write_volatile((desc + 16 * i) as *mut u64, (buffers + i * BUF) as u64);
            }
            write(desc, 16 * i + 12, tx as u32);
        }
        fence(Release);
        write(base, reg, desc as u32);
        write(base, reg + 4, 0);
        write(base, reg + 8, (N * 16) as u32);
        write(base, reg + 16, 0);
        write(base, reg + 24, if tx { 0 } else { (N - 1) as u32 });
        Self {
            at: 0,
            desc,
            buffers,
            tail: base + reg + 24,
            packets: 0,
            bytes: 0,
            bad: 0,
            icmp_errors: 0,
            last_icmp: 0,
        }
    }
    // Drop fragments before transport demultiplexing. No reassembly arena.
    fn admit(&mut self, n: usize) -> bool {
        let b =
            unsafe { core::slice::from_raw_parts((self.buffers + self.at * BUF) as *const u8, n) };
        if b[12..14] != [8, 0] {
            return true;
        }
        let Ok(ip) = Ipv4Packet::new_checked(&b[14..]) else {
            return false;
        };
        if ip.version() != 4
            || ip.hop_limit() == 0
            || ip.more_frags()
            || ip.frag_offset() != 0
            || !ip.verify_checksum()
        {
            return false;
        }
        if ip.next_header() == IpProtocol::Icmp {
            let d = ip.payload();
            if matches!(d.first(), Some(3 | 11 | 12))
                && Icmpv4Packet::new_checked(d).is_ok_and(|icmp| icmp.verify_checksum())
            {
                self.icmp_errors += 1;
                self.last_icmp = (d[0] as u64) << 8 | d[1] as u64;
            }
        }
        true
    }
    fn ready(&self) -> bool {
        read(self.desc, 16 * self.at + 12) & 1 != 0
    }
    fn advance(&mut self, tx: bool) {
        let old = self.at;
        write(self.desc, old * 16 + 12, 0);
        self.at = (old + 1) % N;
        fence(Release);
        write(self.tail, 0, if tx { self.at } else { old } as u32);
    }
}
impl Card {
    pub fn new(dev: pci::Device) -> Result<Self, &'static str> {
        let base = dev.ethernet_bar().ok_or("invalid BAR")?;
        paging::map_nic(base)?;
        let dma = Pages::dma(DMA / 4096, 1, 1usize << 32)?;
        let p = dma.physical().0;
        dev.enable_memory_and_bus_mastering();
        write(base, 0xd8, u32::MAX);
        write(base, 0, 1 << 26);
        let mut left = 100_000;
        while read(base, 0) & (1 << 26) != 0 {
            if left == 0 {
                return Err("reset timeout");
            }
            left -= 1;
        }
        write(base, 0xd8, u32::MAX);
        read(base, 0xc0);
        let mut mac = [0; 6];
        mac[..4].copy_from_slice(&read(base, 0x5400).to_le_bytes());
        let high = read(base, 0x5404);
        mac[4..].copy_from_slice(&(high as u16).to_le_bytes());
        if mac[0] & 1 != 0 || mac == [0; 6] {
            return Err("bad MAC");
        }
        write(base, 0x5404, high | 1 << 31);
        write(base, 0, read(base, 0) | 1 << 6);
        for i in 0..128 {
            write(base, 0x5200 + i * 4, 0);
        }
        let rx = Ring::new(p, p + 4096, base, 0x2800, false);
        let tx = Ring::new(p + 1024, p + 4096 + N * BUF, base, 0x3800, true);
        write(base, 0x410, 0x0060200a);
        write(base, 0x400, 2 | 8 | 15 << 4 | 64 << 12);
        write(base, 0x100, 2 | 1 << 15 | 1 << 26);
        let line = dev.read32(0x3c) as u8;
        if (9..=11).contains(&line) {
            IRQ.store(base | line as usize, Release);
            unsafe {
                outb(0x21, inb(0x21) & !4);
                outb(0xa1, inb(0xa1) & !(1 << (line - 8)));
            }
            write(base, 0xd0, 4 | 64 | 128);
        }
        Ok(Self {
            base,
            _dma: dma,
            mac,
            rx,
            tx,
            budget: 0,
        })
    }
    pub fn up(&self) -> bool {
        read(self.base, 8) & 2 != 0
    }
    pub fn losses(&self) -> u64 {
        self.rx.bad + OVER.load(Relaxed) as u64
    }
}
pub struct Rx<'a>(&'a mut Ring, usize);
pub struct Tx<'a>(&'a mut Ring);
impl phy::Device for Card {
    type RxToken<'a> = Rx<'a>;
    type TxToken<'a> = Tx<'a>;
    fn capabilities(&self) -> phy::DeviceCapabilities {
        let mut c = phy::DeviceCapabilities::default();
        c.max_transmission_unit = 1514;
        c.max_burst_size = Some(N / 2);
        c
    }
    fn receive(&mut self, _: Instant) -> Option<(Rx<'_>, Tx<'_>)> {
        while self.budget > 0 && self.rx.ready() && self.tx.ready() {
            self.budget -= 1;
            fence(Acquire);
            let r = &mut self.rx;
            let status = read(r.desc, r.at * 16 + 12);
            let n = (read(r.desc, r.at * 16 + 8) & 0xffff) as usize;
            if status & 0x9f02 == 2 && (14..=1514).contains(&n) && r.admit(n) {
                return Some((Rx(&mut self.rx, n), Tx(&mut self.tx)));
            }
            r.bad += 1;
            r.advance(false);
        }
        None
    }
    fn transmit(&mut self, _: Instant) -> Option<Tx<'_>> {
        if !self.tx.ready() {
            self.tx.bad += 1;
            return None;
        }
        Some(Tx(&mut self.tx))
    }
}
impl Drop for Rx<'_> {
    fn drop(&mut self) {
        self.0.advance(false);
    }
}
impl phy::RxToken for Rx<'_> {
    fn consume<R, F: FnOnce(&[u8]) -> R>(self, f: F) -> R {
        let n = self.1;
        self.0.packets += 1;
        self.0.bytes += n as u64;
        unsafe {
            f(core::slice::from_raw_parts(
                (self.0.buffers + self.0.at * BUF) as *const u8,
                n,
            ))
        }
    }
}
impl phy::TxToken for Tx<'_> {
    fn consume<R, F: FnOnce(&mut [u8]) -> R>(self, n: usize, f: F) -> R {
        assert!(n <= 1514);
        fence(Acquire);
        let r = self.0;
        let result = unsafe {
            f(core::slice::from_raw_parts_mut(
                (r.buffers + r.at * BUF) as *mut u8,
                n,
            ))
        };
        write(r.desc, r.at * 16 + 8, n as u32 | 0x0b000000);
        r.packets += 1;
        r.bytes += n as u64;
        r.advance(true);
        result
    }
}
