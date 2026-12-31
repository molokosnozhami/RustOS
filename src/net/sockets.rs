use super::*;
use tcp::State::*;
const TCP: u64 = 1;
const UDP: u64 = 2;
const ICMP: u64 = 3;
pub struct Socket(usize);
pub(super) struct Entry {
    pub(super) h: SocketHandle,
    kind: u64,
    mem: KernelRegion,
    local: u16,
    peer: u64,
    from: u64,
    listener: bool,
    stale: bool,
    opened: bool,
    closing: u64,
    start: u64,
}
unsafe fn slice<T>(b: &KernelRegion, offset: usize, n: usize) -> &'static mut [T] {
    assert!(offset + n * size_of::<T>() <= b.len());
    core::slice::from_raw_parts_mut((b.addr() + offset) as *mut T, n)
}
fn packet<T: Copy>(b: &KernelRegion, i: usize, empty: T) -> (&'static mut [T], &'static mut [u8]) {
    const Q: usize = 4;
    assert!(size_of::<T>() * Q <= 512 && align_of::<T>() <= 4096);
    let at = i * 8192;
    unsafe {
        for j in 0..Q {
            ((b.addr() + at) as *mut T).add(j).write(empty);
        }
        (slice(b, at, Q), slice(b, at + 512, 7680))
    }
}
impl Net {
    fn allocate(&mut self, kind: u64) -> Result<usize> {
        if !self.link {
            return Err(ENETDOWN);
        }
        if self.address == 0 {
            return Err(ENETUNREACH);
        }
        if !matches!(kind, TCP | UDP | ICMP) {
            return Err(EINVAL);
        }
        let slot = self.slots.reserve().map_err(|_| ENOMEM)?;
        // Each live ID owns a disjoint virtual window (12 pages for TCP,
        // just the first four for UDP/ICMP). No physical contiguity required.
        let count = if kind == TCP { 12 } else { 4 };
        let b = KernelRegion::new(BUFFERS + slot.id * 12 * PAGE, count).map_err(|_| ENOMEM)?;
        self.reserve_socket()?;
        let h = match kind {
            TCP => {
                let mut s = tcp::Socket::new(
                    tcp::SocketBuffer::new(unsafe { slice::<u8>(&b, 0, 32768) }),
                    tcp::SocketBuffer::new(unsafe { slice::<u8>(&b, 32768, 16384) }),
                );
                s.set_timeout(Some(Duration::from_secs(25)));
                s.set_congestion_control(tcp::CongestionControl::Reno);
                self.set.add(s)
            }
            UDP => {
                let q = |i| {
                    let (m, d) = packet(&b, i, udp::PacketMetadata::EMPTY);
                    udp::PacketBuffer::new(m, d)
                };
                self.set.add(udp::Socket::new(q(0), q(1)))
            }
            ICMP => {
                let q = |i| {
                    let (m, d) = packet(&b, i, icmp::PacketMetadata::EMPTY);
                    icmp::PacketBuffer::new(m, d)
                };
                self.set.add(icmp::Socket::new(q(0), q(1)))
            }
            _ => return Err(EINVAL),
        };
        let id = self.slots.insert(
            slot,
            Entry {
                h,
                kind,
                mem: b,
                local: 0,
                peer: 0,
                from: 0,
                listener: false,
                stale: false,
                opened: false,
                closing: 0,
                start: ms(),
            },
        );
        self.live += 1;
        self.buffer_bytes += count * PAGE;
        self.peak = self.peak.max(self.memory());
        Ok(id)
    }
    fn release(&mut self, id: usize) {
        let e = self.slots.remove(id);
        self.set.remove(e.h);
        self.live -= 1;
        self.buffer_bytes -= e.mem.len();
        drop(e);
        self.shrink();
    }
    pub(super) fn invalidate(&mut self) {
        self.slots.retain(|e| {
            e.stale = true;
            match e.kind {
                TCP => self.set.get_mut::<tcp::Socket>(e.h).abort(),
                UDP => self.set.get_mut::<udp::Socket>(e.h).close(),
                _ => (),
            }
            true
        });
    }
    pub(super) fn cleanup(&mut self) {
        let before = self.live;
        self.slots.retain(|e| {
            if e.kind != TCP {
                return true;
            }
            let s = self.set.get::<tcp::Socket>(e.h);
            if matches!(s.state(), Established | CloseWait) {
                e.opened = true;
            }
            if e.closing != 0
                && (e.stale || matches!(s.state(), Closed | TimeWait) || ms() >= e.closing)
            {
                self.set.remove(e.h);
                self.live -= 1;
                self.buffer_bytes -= e.mem.len();
                return false;
            }
            true
        });
        if before != self.live {
            self.shrink();
        }
    }
    fn bind(&mut self, id: usize, addr: u64, port: u64) -> Result {
        if addr != 0 && addr != self.address as u64 {
            return Err(EINVAL);
        }
        let e = self.slots.get(id).unwrap();
        if e.local != 0 || port > 65535 {
            return Err(EINVAL);
        }
        let p = if port == 0 {
            // A single scan, even if a long range of local ports is in use.
            // This temporary bitmap is for the protocol's 16-bit numbers;
            // unbound sockets and accepted connections need no new port.
            let mut used = [0u64; 1024];
            for s in self.slots.iter().filter(|s| s.kind == e.kind && !s.stale) {
                used[s.local as usize / 64] |= 1 << (s.local % 64);
            }
            let mut picked = None;
            for _ in 1024..=u16::MAX {
                let p = self.next;
                self.next = p.wrapping_add(1).max(1024);
                if used[p as usize / 64] & (1 << (p % 64)) == 0 {
                    picked = Some(p);
                    break;
                }
            }
            picked.ok_or(EADDRINUSE)?
        } else {
            let p = port as u16;
            if (e.kind == UDP && p == 68)
                || self
                    .slots
                    .iter()
                    .any(|x| x.kind == e.kind && x.local == p && !x.stale)
            {
                return Err(EADDRINUSE);
            }
            p
        };
        match e.kind {
            ICMP => self
                .set
                .get_mut::<icmp::Socket>(e.h)
                .bind(icmp::Endpoint::Ident(p))
                .map_err(|_| EINVAL)?,
            UDP => self
                .set
                .get_mut::<udp::Socket>(e.h)
                .bind((ip(self.address), p))
                .map_err(|_| EINVAL)?,
            _ => (),
        }
        self.slots.at_mut(id).local = p;
        Ok(p as u64)
    }
    fn accept(&mut self, id: usize) -> Result<usize> {
        let e = self.slots.get(id).unwrap();
        if !e.listener || e.stale {
            return Err(EINVAL);
        }
        let port = e.local;
        let s = self.set.get::<tcp::Socket>(e.h);
        if !matches!(s.state(), Established | CloseWait) {
            return Err(EAGAIN);
        }
        let r = s.remote_endpoint().ok_or(ENOTCONN)?;
        let next = self.allocate(TCP)?;
        let other = self.slots.at_mut(next);
        if self
            .set
            .get_mut::<tcp::Socket>(other.h)
            .listen((ip(self.address), port))
            .is_err()
        {
            self.release(next);
            return Err(EINVAL);
        }
        other.local = port;
        other.listener = true;
        // The listener's shared description will follow 'next'. Data
        // buffers must never change owners when accept returns.
        let e = self.slots.at_mut(id);
        e.listener = false;
        e.peer = v4(r.addr) | (r.port as u64) << 32;
        Ok(next)
    }
    fn control(&mut self, id: usize, op: u64, a: u64, b: u64) -> Result {
        let e = self.slots.get(id).unwrap();
        if e.stale || !self.link {
            return Err(ENETDOWN);
        }
        if op == 1 {
            return self.bind(id, a, b);
        }
        if op == 2 && e.local == 0 {
            self.bind(id, 0, 0)?;
        }
        let e = self.slots.at_mut(id);
        let h = e.h;
        match op {
            2 => {
                if !valid(a as u32) || a > u32::MAX as u64 || b > 65535 || b == 0 && e.kind != ICMP
                {
                    return Err(EINVAL);
                }
                if self.router == 0
                    && !Ipv4Cidr::new(ip(self.address), self.prefix).contains_addr(&ip(a as u32))
                {
                    return Err(ENETUNREACH);
                }
                if e.kind == TCP {
                    if e.peer != 0 || e.listener {
                        return Err(EINVAL);
                    }
                    self.set
                        .get_mut::<tcp::Socket>(h)
                        .connect(
                            self.iface.as_mut().unwrap().context(),
                            (ip(a as u32), b as u16),
                            (ip(self.address), e.local),
                        )
                        .map_err(|_| EINVAL)?;
                }
                e.peer = a | b << 32;
                e.start = ms();
                self.dirty = true;
            }
            3 => {
                let (r, w) = match e.kind {
                    TCP => {
                        let s = self.set.get::<tcp::Socket>(h);
                        if s.state() == Closed {
                            return Err(if e.opened {
                                ECONNRESET
                            } else if e.peer == 0 {
                                ENOTCONN
                            } else if ms() - e.start >= 25000 {
                                ETIMEDOUT
                            } else {
                                ECONNREFUSED
                            });
                        }
                        if e.listener {
                            (matches!(s.state(), Established | CloseWait), false)
                        } else {
                            (s.can_recv() || e.opened && !s.may_recv(), s.can_send())
                        }
                    }
                    UDP => {
                        let s = self.set.get::<udp::Socket>(h);
                        (s.can_recv(), s.can_send())
                    }
                    _ => {
                        let s = self.set.get::<icmp::Socket>(h);
                        (s.can_recv(), s.can_send())
                    }
                };
                if !(1..=3).contains(&a) {
                    return Err(EINVAL);
                }
                let mask = (r as u64 | (w as u64) << 1) & a;
                return if mask != 0 {
                    Ok(mask)
                } else if b == 0 {
                    Err(EAGAIN)
                } else if ms() >= b {
                    Err(ETIMEDOUT)
                } else {
                    Err(0)
                }; // Park
            }
            4 if e.kind == TCP && !e.listener => {
                self.set.get_mut::<tcp::Socket>(h).close();
                self.dirty = true;
            }
            5 if e.kind == TCP && e.local != 0 && e.peer == 0 => {
                self.set
                    .get_mut::<tcp::Socket>(h)
                    .listen((ip(self.address), e.local))
                    .map_err(|_| EINVAL)?;
                e.listener = true;
            }
            7 => return Ok(if e.from == 0 { e.peer } else { e.from }),
            8 => return Ok(self.address as u64 | (e.local as u64) << 32),
            _ => return Err(EINVAL),
        }
        Ok(0)
    }
    fn io(&mut self, id: usize, buf: &mut [u8], read: bool) -> Result<usize> {
        let e = self.slots.at_mut(id);
        if e.stale || !self.link {
            return Err(ENETDOWN);
        }
        if e.listener || e.local == 0 {
            return Err(ENOTCONN);
        }
        self.dirty = true;
        if e.kind == TCP {
            let s = self.set.get_mut::<tcp::Socket>(e.h);
            if s.state() == Closed {
                return Err(ECONNRESET);
            }
            if buf.is_empty() {
                return Ok(0);
            }
            let n = if read {
                if !s.may_recv() && e.opened {
                    return Ok(0);
                }
                s.recv_slice(buf).map_err(|_| ENOTCONN)?
            } else {
                s.send_slice(buf).map_err(|_| EPIPE)?
            };
            return if n == 0 { Err(EAGAIN) } else { Ok(n) };
        }
        let addr = ip(e.peer as u32);
        if !read {
            if e.peer == 0 {
                return Err(ENOTCONN);
            }
            if buf.len() > 1472 {
                return Err(EMSGSIZE);
            }
            if e.kind == UDP {
                self.set
                    .get_mut::<udp::Socket>(e.h)
                    .send_slice(buf, (addr, (e.peer >> 32) as u16))
                    .map_err(|_| EAGAIN)?;
            } else {
                if buf.len() < 8 || buf[0] != 8 || buf[1] != 0 || buf[4..6] != e.local.to_be_bytes()
                {
                    return Err(EINVAL);
                }
                self.set
                    .get_mut::<icmp::Socket>(e.h)
                    .send_slice(buf, addr.into())
                    .map_err(|_| EAGAIN)?;
            }
            return Ok(buf.len());
        }
        let (data, source) = if e.kind == UDP {
            let (d, m) = self
                .set
                .get_mut::<udp::Socket>(e.h)
                .recv()
                .map_err(|_| EAGAIN)?;
            (d, v4(m.endpoint.addr) | (m.endpoint.port as u64) << 32)
        } else {
            let (d, src) = self
                .set
                .get_mut::<icmp::Socket>(e.h)
                .recv()
                .map_err(|_| EAGAIN)?;
            (d, v4(src))
        };
        if e.peer != 0 && source != e.peer {
            return Err(EAGAIN);
        }
        if data.len() > buf.len() {
            return Err(EMSGSIZE);
        }
        buf[..data.len()].copy_from_slice(data);
        e.from = source;
        Ok(data.len())
    }
}
impl Socket {
    pub fn new(kind: u64) -> Result<Self> {
        with(|n| n.allocate(kind)).map(Self)
    }
    pub fn accept(&mut self) -> Result<Self> {
        let next = with(|n| n.accept(self.0))?;
        Ok(Self(core::mem::replace(&mut self.0, next)))
    }
    pub fn readable_or_writable(&self, event: u64) -> Result {
        with(|n| n.control(self.0, 3, event, 0))
    }
    pub fn control(&self, f: idle::Frame) -> Result {
        with(|n| n.control(self.0, f.rdi, f.rdx, f.r10))
    }
    pub fn io(&self, b: &mut [u8], read: bool) -> Result<usize> {
        with(|n| n.io(self.0, b, read))
    }
}
impl Drop for Socket {
    fn drop(&mut self) {
        let _ = with(|n| {
            let e = n.slots.at_mut(self.0);
            if e.kind == TCP && !e.stale && e.opened {
                n.set.get_mut::<tcp::Socket>(e.h).close();
                e.closing = ms() + 2000;
                n.dirty = true;
            } else {
                n.release(self.0);
            }
            Ok(())
        });
    }
}
