//! xHCI direct root ports. One interrupter polled by the BSP. Each port
//! owns one page for the device context, three transfer rings (EP0 plus
//! two BOT endpoints or one HID endpoint), and an interrupt report buffer.
//! No address, ring slot or DMA page is recycled across a failed reset.
use super::host::{delay, get, set, wait, Pipe, Speed, BYTES, LOST, PORTS};
use crate::{
    fs::Result,
    idle,
    memory::{Buffer, Pages},
    pci,
};
use core::sync::atomic::{fence, Ordering::*};
const PAGE: usize = 4096;
const EVENTS: usize = 128;
const CHANGE: u32 = 0x00fe0000;
const IOC: u32 = 1 << 5;
const ISP: u32 = 1 << 2;
#[derive(Clone, Copy, Default)]
struct Ring {
    base: usize,
    pos: usize,
    cycle: u32,
}
fn trb(at: usize, addr: u64, status: u32, ctrl: u32) {
    set(at, addr as u32);
    set(at + 4, (addr >> 32) as u32);
    set(at + 8, status);
    fence(Release);
    set(at + 12, ctrl);
}
impl Ring {
    fn new(base: usize) -> Self {
        Self {
            base,
            pos: 0,
            cycle: 1,
        }
    }
    fn push(&mut self, addr: u64, status: u32, ctrl: u32) -> usize {
        let at = self.base + 16 * self.pos;
        self.pos += 1;
        if self.pos == 31 {
            // Publish the link before the last payload can be consumed.
            trb(at + 16, self.base as u64, 0, (6 << 10) | 2 | self.cycle);
            self.pos = 0;
        }
        trb(at, addr, status, ctrl | self.cycle);
        if self.pos == 0 {
            self.cycle ^= 1
        }
        at
    }
}
#[derive(Clone, Copy, Default)]
struct Port {
    slot: u32,
    speed: u32,
    rings: [Ring; 3],
    dci: [u32; 3],
    hid: usize,
    report: Option<usize>,
}
#[derive(Clone, Copy)]
struct Event {
    at: usize,
    code: u32,
    left: usize,
    slot: u32,
    ep: u32,
    kind: u32,
}
pub struct Host {
    _arena: Pages,
    op: usize,
    door: usize,
    ir: usize,
    dma: usize,
    stride: usize,
    slots: usize,
    scratch: usize,
    command: Ring,
    event: usize,
    cycle: u32,
    state: Buffer<Port, { PORTS + 1 }>,
    pub ports: usize,
    pub online: bool,
    pub pending: u64,
    pub completed: usize,
}
fn legacy(base: usize, len: usize, mut off: usize) -> Result<()> {
    for _ in 0..256 {
        if off == 0 {
            return Ok(());
        }
        if off + 8 > len {
            break;
        }
        let at = base + off;
        let v = get(at);
        if v & 255 == 1 {
            set(at, v | 1 << 24);
            wait(|| get(at) & (1 << 16) == 0, "xHCI BIOS ownership timeout")?;
            set(at + 4, 0);
            return Ok(());
        }
        let next = ((v >> 8) & 255) as usize;
        if next == 0 {
            return Ok(());
        }
        off += 4 * next;
    }
    Err("invalid xHCI extended capabilities")
}
fn ptr(at: usize, v: usize) {
    set(at, v as u32);
    set(at + 4, 0)
}
fn index(pipe: Pipe) -> u32 {
    2 * (pipe.endpoint as u32 & 15) + ((pipe.endpoint >> 7) as u32)
}
fn endpoint(ctx: usize, ring: usize, ty: u32, mps: u16, period: u32) {
    let interrupt = ty == 7;
    set(ctx, period << 16);
    set(ctx + 4, 6 | (ty << 3) | ((mps as u32) << 16));
    ptr(ctx + 8, ring | 1);
    set(
        ctx + 16,
        if interrupt {
            8 | ((mps as u32) << 16)
        } else if ty == 4 {
            8
        } else {
            mps as u32
        },
    );
}
impl Host {
    pub fn new(dev: pci::Device) -> Result<Self> {
        let (bar, len) = dev.usb_bar()?;
        if len < 4096 {
            return Err("short xHCI BAR");
        }
        let op = (get(bar) & 255) as usize;
        let hcs = get(bar + 4);
        let hcs2 = get(bar + 8);
        let hcc = get(bar + 16);
        let ports = (hcs >> 24) as usize;
        let slots = ports.min((hcs & 255) as usize);
        let door = (get(bar + 20) & !3) as usize;
        let runtime = (get(bar + 24) & !31) as usize;
        if op < 32
            || op & 3 != 0
            || !(1..=PORTS).contains(&ports)
            || slots == 0
            || op + 0x400 + 16 * ports > len
            || door == 0
            || door + 4 * (slots + 1) > len
            || runtime == 0
            || runtime + 64 > len
            || get(bar + op + 8) & 1 == 0
        {
            return Err("unsupported xHCI register layout or ports");
        }
        let stride = if hcc & 4 != 0 { 64 } else { 32 };
        let scratch = (((hcs2 >> 16) & 0x3e0) | (hcs2 >> 27)) as usize;
        legacy(bar, len, 4 * (hcc >> 16) as usize)?;
        let state = Buffer::filled(Port::default())?;
        let pages = Pages::dma(5 + ports + scratch + scratch.div_ceil(512), 2, 1usize << 32)?;
        let dma = pages.physical().0;
        Ok(Self {
            _arena: pages,
            op: bar + op,
            door: bar + door,
            ir: bar + runtime + 32,
            dma,
            stride,
            slots,
            scratch,
            state,
            ports,
            command: Ring::default(),
            event: 0,
            cycle: 1,
            online: false,
            pending: 0,
            completed: 0,
        })
    }
    pub fn kib(&self) -> usize {
        (5 + self.ports + self.scratch + self.scratch.div_ceil(512)) * 4
    }
    fn output(&self, p: usize) -> usize {
        self.dma + (4 + p) * PAGE
    }
    fn input(&self) -> usize {
        self.dma + 4 * PAGE
    }
    fn clear_input(&self) -> usize {
        let input = self.input();
        unsafe { core::ptr::write_bytes(input as *mut u8, 0, PAGE) }
        input
    }
    fn port_addr(&self, p: usize) -> usize {
        self.op + 0x400 + (p - 1) * 16
    }
    pub fn port(&self, p: usize) -> u32 {
        get(self.port_addr(p))
    }
    pub fn changed(&self) -> bool {
        (1..=self.ports).any(|p| self.port(p) & (1 << 17) != 0)
    }
    pub fn disable(&self, p: usize) {
        set(self.port_addr(p), 512 | 2)
    }
    pub fn halt(&mut self) -> Result<()> {
        self.online = false;
        set(self.op, 0);
        wait(|| get(self.op + 4) & 1 != 0, "xHCI halt timeout")?;
        set(self.op, 2);
        wait(
            || get(self.op) & 2 == 0 && get(self.op + 4) & (1 << 11) == 0,
            "xHCI reset timeout",
        )?;
        self.pending = 0;
        Ok(())
    }
    pub fn reset(&mut self) -> Result<()> {
        self.halt()?;
        unsafe { core::ptr::write_bytes(self.dma as *mut u8, 0, self.kib() * 1024) }
        self.state.fill(Port::default());
        self.event = 0;
        self.cycle = 1;
        self.command = Ring::new(self.dma + 1024);
        if self.scratch != 0 {
            let array = self.dma + (5 + self.ports) * PAGE;
            ptr(self.dma, array);
            for i in 0..self.scratch {
                ptr(
                    array + i * 8,
                    array + (self.scratch.div_ceil(512) + i) * PAGE,
                )
            }
        }
        let erst = self.dma + 512;
        ptr(erst, self.dma + PAGE);
        set(erst + 8, EVENTS as u32);
        set(self.op + 56, self.slots as u32);
        ptr(self.op + 48, self.dma);
        ptr(self.op + 24, self.command.base | 1);
        set(self.ir, 0);
        set(self.ir + 8, 1);
        ptr(self.ir + 24, self.dma + PAGE);
        ptr(self.ir + 16, erst);
        fence(Release);
        set(self.op, 1);
        wait(|| get(self.op + 4) & 1 == 0, "xHCI run timeout")?;
        for p in 1..=self.ports {
            set(self.port_addr(p), 512)
        }
        delay(11);
        for p in 1..=self.ports {
            set(self.port_addr(p), 512 | CHANGE)
        }
        self.online = true;
        Ok(())
    }
    fn event(&mut self) -> Result<Option<Event>> {
        if get(self.op + 4) & 0x1005 != 0 {
            return Err("xHCI controller halted");
        }
        let at = self.dma + PAGE + self.event * 16;
        let c = get(at + 12);
        if c & 1 != self.cycle {
            return Ok(None);
        }
        fence(Acquire);
        let s = get(at + 8);
        let e = Event {
            at: get(at) as usize | ((get(at + 4) as usize) << 32),
            code: s >> 24,
            left: (s & 0xffffff) as usize,
            slot: c >> 24,
            ep: (c >> 16) & 31,
            kind: (c >> 10) & 63,
        };
        self.event += 1;
        if self.event == EVENTS {
            self.event = 0;
            self.cycle ^= 1;
        }
        fence(Release);
        ptr(self.ir + 24, (self.dma + PAGE + self.event * 16) | 8);
        self.completed += 1;
        Ok(Some(e))
    }
    fn background(&mut self, e: Event) -> Result<()> {
        if e.kind == 34 {
            return Ok(());
        } // PORTSC change bits drive rescan.
        if e.kind == 32 && e.at != 0 {
            for s in &mut self.state[1..=self.ports] {
                if e.at == s.hid && e.slot == s.slot && e.ep == s.dci[1] {
                    if !matches!(e.code, 1 | 13) || e.left > 8 {
                        return Err("xHCI HID transfer failed");
                    }
                    s.report = Some(8 - e.left);
                    s.hid = 0;
                    return Ok(());
                }
            }
        }
        Err("unexpected xHCI event")
    }
    pub fn reap(&mut self) -> Result<()> {
        while let Some(e) = self.event()? {
            self.background(e)?
        }
        Ok(())
    }
    fn ring(&self, slot: u32, ep: u32) {
        fence(Release);
        set(self.door + slot as usize * 4, ep)
    }
    fn command(&mut self, ty: u32, slot: u32, input: usize) -> Result<u32> {
        self.pending |= 1;
        let token = self
            .command
            .push(input as u64, 0, (ty << 10) | (slot << 24));
        self.ring(0, 0);
        let start = idle::now();
        loop {
            if idle::now() - start >= 100 {
                return Err("xHCI command timeout");
            }
            if let Some(e) = self.event()? {
                if e.kind == 33 && e.at == token {
                    self.pending &= !1;
                    if e.code != 1
                        || e.slot == 0
                        || e.slot as usize > self.slots
                        || (slot != 0 && slot != e.slot)
                    {
                        return Err("xHCI command failed");
                    }
                    return Ok(e.slot);
                }
                self.background(e)?
            }
        }
    }
    pub fn reset_port(&mut self, p: usize) -> Result<Speed> {
        let at = self.port_addr(p);
        if self.port(p) & 2 == 0 || (self.port(p) >> 10) & 15 < 4 {
            set(at, 512 | 16);
            wait(|| get(at) & 16 == 0, "xHCI port reset timeout")?;
            delay(2);
        }
        let status = get(at);
        if status & 0x20003 != 3 {
            return Err("xHCI port not enabled");
        }
        set(at, 512 | (CHANGE & !(1 << 17)));
        let id = (status >> 10) & 15;
        let speed = match id {
            1 => Speed::Full,
            2 => Speed::Low,
            3 => Speed::High,
            4 | 5 => Speed::Super,
            _ => return Err("unsupported xHCI speed"),
        };
        let slot = self.command(9, 0, 0)?;
        let out = self.output(p);
        ptr(self.dma + 8 * slot as usize, out);
        let input = self.clear_input();
        set(input + 4, 3);
        set(input + self.stride, (id << 20) | (1 << 27));
        set(input + self.stride + 4, (p as u32) << 16);
        let state = &mut self.state[p];
        state.slot = slot;
        state.speed = id;
        state.dci[0] = 1;
        state.rings[0] = Ring::new(out + 2048);
        endpoint(input + 2 * self.stride, out + 2048, 4, speed.packet(), 0);
        self.command(11, slot, input)?;
        Ok(speed)
    }
    pub fn ep0(&mut self, p: usize, mps: u16) -> Result<()> {
        if self.state[p].speed == 1 && mps != 8 {
            let input = self.clear_input();
            set(input + 4, 2);
            set(input + 2 * self.stride + 4, (mps as u32) << 16);
            self.command(13, self.state[p].slot, input)?;
        }
        Ok(())
    }
    pub fn configure(&mut self, p: usize, pipes: &[Pipe], interval: u8) -> Result<()> {
        let input = self.clear_input();
        let out = self.output(p);
        let state = &mut self.state[p];
        let mut flags = 1;
        let mut highest = 1;
        for (i, &pipe) in pipes.iter().enumerate() {
            let dci = index(pipe);
            highest = highest.max(dci);
            flags |= 1 << dci;
            let ring = out + 2048 + (i + 1) * 512;
            state.dci[i + 1] = dci;
            state.rings[i + 1] = Ring::new(ring);
            let ty = if interval != 0 {
                7
            } else if pipe.endpoint & 128 != 0 {
                6
            } else {
                2
            };
            let period = if interval == 0 {
                0
            } else if state.speed <= 2 {
                interval.ilog2() + 3
            } else {
                interval as u32 - 1
            };
            endpoint(
                input + (dci as usize + 1) * self.stride,
                ring,
                ty,
                pipe.mps,
                period,
            );
        }
        set(input + 4, flags);
        set(input + self.stride, (state.speed << 20) | (highest << 27));
        set(input + self.stride + 4, (p as u32) << 16);
        let slot = state.slot;
        self.command(12, slot, input)?;
        Ok(())
    }
    fn transfer(
        &mut self,
        p: usize,
        pipe: Pipe,
        setup: Option<[u8; 8]>,
        bytes: &mut [u8],
    ) -> Result<usize> {
        if bytes.len() > BYTES || !self.online {
            return Err("invalid xHCI transfer");
        }
        if self.port(p) & 0x20003 != 3 {
            return Err(LOST);
        }
        let state = &mut self.state[p];
        let slot = state.slot;
        let ep = if setup.is_some() { 1 } else { index(pipe) };
        let i = state
            .dci
            .iter()
            .position(|&id| id == ep)
            .ok_or("unconfigured xHCI endpoint")?;
        let ring = &mut state.rings[i];
        let buf = self.dma + 2 * PAGE;
        let n = bytes.len();
        let input = setup.map_or(pipe.endpoint & 128 != 0, |s| s[0] & 128 != 0);
        if !input {
            unsafe { core::ptr::copy_nonoverlapping(bytes.as_ptr(), buf as *mut u8, n) }
        }
        let mut data = 0;
        let token = if let Some(packet) = setup {
            let trt = if n == 0 {
                0
            } else if input {
                3
            } else {
                2
            };
            ring.push(u64::from_le_bytes(packet), 8, 2 << 10 | 1 << 6 | trt << 16);
            if n > 0 {
                data = ring.push(buf as u64, n as u32, 3 << 10 | ISP | ((input as u32) << 16));
            }
            ring.push(0, 0, 4 << 10 | IOC | ((!input as u32) << 16))
        } else {
            ring.push(buf as u64, n as u32, 1 << 10 | IOC | ISP)
        };
        self.pending |= 1;
        self.ring(slot, ep);
        let start = idle::now();
        let mut got = n;
        loop {
            if self.port(p) & 0x20003 != 3 {
                return Err(LOST);
            }
            if idle::now() - start >= 100 {
                return Err("xHCI transfer timeout");
            }
            if let Some(e) = self.event()? {
                if e.kind != 32 || e.slot != slot || e.ep != ep {
                    self.background(e)?;
                    continue;
                }
                if !matches!(e.code, 1 | 13) || e.left > n {
                    self.pending &= !1;
                    return Err("xHCI transfer failed");
                }
                if e.code == 13 {
                    got = n - e.left
                }
                if e.at == token {
                    break;
                }
                if e.at != data || data == 0 {
                    return Err("stale xHCI transfer event");
                }
            }
        }
        self.pending &= !1;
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
        self.transfer(p, pipe, Some(setup), data)
    }
    pub fn bulk(&mut self, p: usize, pipe: &mut Pipe, data: &mut [u8]) -> Result<usize> {
        self.transfer(p, *pipe, None, data)
    }
    fn arm(&mut self, p: usize) {
        let addr = self.output(p) + 3712;
        let s = &mut self.state[p];
        s.hid = s.rings[1].push(addr as u64, 8, 1 << 10 | IOC | ISP);
        let (slot, ep) = (s.slot, s.dci[1]);
        self.pending |= 1 << p;
        self.ring(slot, ep)
    }
    pub fn periodic(&mut self, p: usize, _pipe: Pipe, _interval: u8) {
        self.arm(p)
    }
    pub fn enable_periodic(&self) {}
    pub fn interrupt(&mut self, p: usize, data: &mut [u8; 8]) -> Result<usize> {
        let Some(n) = self.state[p].report.take() else {
            return Ok(0);
        };
        *data = unsafe { ((self.output(p) + 3712) as *const [u8; 8]).read_volatile() };
        self.arm(p);
        Ok(n)
    }
}
