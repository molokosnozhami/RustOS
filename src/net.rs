//! Single-CPU supervisor network service. IRQ handlers do not touch STACK.
//! No calls into scheduler or disk while the stack is borrowed.
mod e1000;
pub use e1000::{irq, irq_pending};
mod sockets;
use crate::{
    idle,
    memory::{paging::KernelRegion, Owned, Pages, Slots, PAGE},
    tasks::apps::abi::*,
};
use core::{cell::UnsafeCell, net::Ipv4Addr};
use smoltcp::{
    iface::{Config, Interface, SocketHandle, SocketSet, SocketStorage},
    socket::{dhcpv4, icmp, tcp, udp},
    time::{Duration, Instant},
    wire::*,
};
pub use sockets::Socket;
type Result<T = u64> = core::result::Result<T, u64>;
fn ms() -> u64 {
    idle::now() * idle::TICK_MS
}
fn now() -> Instant {
    Instant::from_millis(ms() as i64)
}
fn ip(num: u32) -> Ipv4Addr {
    Ipv4Addr::from_bits(num)
}
fn number(ip: Ipv4Addr) -> u64 {
    ip.to_bits() as u64
}
fn v4(a: IpAddress) -> u64 {
    let IpAddress::Ipv4(a) = a;
    number(a)
}
struct Global(UnsafeCell<Option<Owned<Net>>>);
unsafe impl Sync for Global {}
static STACK: Global = Global(UnsafeCell::new(None));
fn with<T>(f: impl FnOnce(&mut Net) -> Result<T>) -> Result<T> {
    unsafe { f((*STACK.0.get()).as_mut().ok_or(ENODEV)?) }
}
// One allocation per stable backing store. Borrowed slices are confined to
// SocketSet and must be removed before dropping the corresponding pages.
fn pages(n: usize) -> Result<Pages> {
    Pages::new(n).map_err(|_| ENOMEM)
}
// Separate virtual windows, not preallocated frames. Each can hold more
// metadata than all of the physical memory currently managed by RustOS.
const PRIMARY: usize = 1 << 32;
const SECONDARY: usize = 2 * PRIMARY;
const BUFFERS: usize = 3 * PRIMARY;

// SAFETY: the previous SocketSet view must have ended. The first 'kept'
// entries are initialized and remain mapped. Never inspect or recreate
// private smoltcp handles; the set borrows the same slots after growth.
unsafe fn socket_set(region: &KernelRegion, kept: usize) -> SocketSet<'static> {
    let ptr = region.addr() as *mut SocketStorage;
    let cap = region.len() / size_of::<SocketStorage>();
    for i in kept..cap {
        ptr.add(i).write(SocketStorage::EMPTY);
    }
    SocketSet::new(core::slice::from_raw_parts_mut(ptr, cap))
}

pub fn allocation_failed() {
    let _ = with(|n| {
        n.refused += 1;
        Ok(())
    });
}
struct Net {
    card: Option<e1000::Card>,
    iface: Option<Interface>,
    set: SocketSet<'static>,
    slots: Slots<sockets::Entry, 32>,
    storage: KernelRegion,
    live: usize,
    buffer_bytes: usize,
    dhcp: Option<SocketHandle>,
    ack: Pages,
    address: u32,
    prefix: u8,
    router: u32,
    dns: u64,
    expiry: u64,
    link: bool,
    last: u64,
    next: u16,
    refused: u64,
    peak: usize,
    dirty: bool,
}
fn setup(d: crate::pci::Device) -> Result<Owned<Net>> {
    let storage = KernelRegion::new(PRIMARY, 1).map_err(|_| ENOMEM)?;
    let seed = unsafe { core::arch::x86_64::_rdtsc() };
    let mut n = Owned::new(Net {
        card: None,
        iface: None,
        set: unsafe { socket_set(&storage, 0) },
        slots: Slots::new([None, None, None]),
        storage,
        live: 0,
        buffer_bytes: 0,
        dhcp: None,
        ack: pages(1)?,
        address: 0,
        prefix: 0,
        router: 0,
        dns: 0,
        expiry: 0,
        link: false,
        last: u64::MAX,
        next: 49152 | (seed as u16 & 16383),
        refused: 0,
        peak: 0,
        dirty: true,
    })
    .map_err(|_| ENOMEM)?;
    // No fallible allocations after the adapter starts DMA. It lives until reset.
    let mut card = e1000::Card::new(d).map_err(|_| EIO)?;
    let mut config = Config::new(EthernetAddress(card.mac).into());
    config.random_seed = seed;
    n.iface = Some(Interface::new(config, &mut card, now()));
    n.card = Some(card);
    n.automatic();
    Ok(n)
}
pub fn init() {
    if let Some(d) = crate::pci::find(|d| {
        d.class == 2 && d.subclass == 0 && d.vendor_id == 0x8086 && d.device_id == 0x100e
    }) {
        match setup(d) {
            Ok(n) => {
                unsafe { *STACK.0.get() = Some(n) };
                crate::Serial.write_str("net: e1000 8086:100e DHCP\r\n");
            }
            Err(_) => crate::Serial.write_str("net: e1000 initialization failed\r\n"),
        }
    }
}
impl Net {
    // Keep room for DHCP even during static configuration. Switching to
    // automatic mode must remain possible when no frames are free.
    fn reserve_socket(&mut self) -> Result<()> {
        let bytes = (self.live + 2) * size_of::<SocketStorage>();
        if bytes > self.storage.len() {
            let old = self.storage.len() / size_of::<SocketStorage>();
            self.storage
                .grow(bytes.div_ceil(PAGE))
                .map_err(|_| ENOMEM)?;
            self.set = SocketSet::new(&mut [][..]);
            self.set = unsafe { socket_set(&self.storage, old) };
        }
        Ok(())
    }

    fn shrink(&mut self) {
        let pages = ((self.live + 1) * size_of::<SocketStorage>()).div_ceil(PAGE);
        if self.storage.len() == PAGE {
            return;
        }
        if self.live == 0 {
            // No allocation on the final close, even at ENOMEM.
            let d = self.dhcp.take().map(|h| self.set.remove(h));
            self.set = SocketSet::new(&mut [][..]);
            self.storage.truncate(1);
            self.set = unsafe { socket_set(&self.storage, 0) };
            self.dhcp = d.map(|s| self.set.add(s));
        } else if pages * 4 * PAGE <= self.storage.len() {
            // Holes may include arbitrarily high handles. Move only live
            // protocol state, not the buffers or users' stable slot IDs.
            let base = if self.storage.addr() == PRIMARY {
                SECONDARY
            } else {
                PRIMARY
            };
            let Ok(smaller) = KernelRegion::new(base, pages) else {
                return;
            };
            let mut next = unsafe { socket_set(&smaller, 0) };
            self.dhcp = self.dhcp.map(|h| next.add(self.set.remove(h)));
            self.slots.retain(|e| {
                e.h = next.add(self.set.remove(e.h));
                true
            });
            self.set = next;
            self.storage = smaller;
        }
    }
    fn configure(&mut self, addr: u32, prefix: u8, router: u32, dns: u64, lease: u32) {
        if self.address != addr || self.prefix != prefix || self.router != router {
            self.invalidate();
        }
        self.address = addr;
        self.prefix = prefix;
        self.router = router;
        self.dns = dns;
        self.expiry = ms() + lease as u64 * 1000;
        let iface = self.iface.as_mut().unwrap();
        iface.update_ip_addrs(|ips| {
            ips.clear();
            if addr != 0 {
                let _ = ips.push(IpCidr::new(ip(addr).into(), prefix));
            }
        });
        iface.routes_mut().remove_default_ipv4_route();
        if router != 0 {
            let _ = iface.routes_mut().add_default_ipv4_route(ip(router));
        }
        self.dirty = true;
    }
    fn automatic(&mut self) {
        if let Some(h) = self.dhcp.take() {
            self.set.remove(h);
        }
        let mut d = dhcpv4::Socket::new();
        d.set_receive_packet_buffer(unsafe {
            core::slice::from_raw_parts_mut(self.ack.physical().0 as *mut u8, 1500)
        });
        self.dhcp = Some(self.set.add(d));
        self.configure(0, 0, 0, 0, 0);
    }
    fn tick(&mut self) -> bool {
        let t = ms();
        let pending = e1000::pending();
        let busy = self.live != 0;
        if !pending && !self.dirty && t.saturating_sub(self.last) < if busy { 10 } else { 200 } {
            return false;
        }
        self.last = t;
        let mut progress = self.dirty;
        self.dirty = false;
        let up = self.card.as_ref().unwrap().up();
        let changed = up != self.link;
        if changed {
            self.link = up;
            self.invalidate();
            if self.dhcp.is_some() {
                self.automatic();
            }
        }
        if up {
            let card = self.card.as_mut().unwrap();
            card.budget = 24;
            progress |= self.iface
                .as_mut()
                .unwrap()
                .poll(now(), card, &mut self.set) == smoltcp::iface::PollResult::SocketStateChanged;
            if let Some(h) = self.dhcp {
                match self.set.get_mut::<dhcpv4::Socket>(h).poll() {
                    Some(dhcpv4::Event::Configured(c)) => {
                        let a = c.address;
                        let router = c.router.map_or(0, |x| x.to_bits());
                        let dns = c.dns_servers.first().map_or(0, |x| x.to_bits());
                        let lease = c
                            .packet
                            .and_then(|p| DhcpRepr::parse(&p).ok()?.lease_duration)
                            .unwrap_or(120);
                        self.configure(
                            a.address().to_bits(),
                            a.prefix_len(),
                            router,
                            u64::from(dns),
                            lease,
                        );
                    }
                    Some(dhcpv4::Event::Deconfigured) => self.configure(0, 0, 0, 0, 0),
                    None => (),
                }
            }
        }
        self.cleanup();
        progress || changed
    }
    fn memory(&self) -> usize {
        e1000::DMA
            + size_of::<Net>().next_multiple_of(4096)
            + self.storage.len()
            + PAGE
            + self.slots.allocated_bytes()
            + self.buffer_bytes
    }
}
pub fn poll() -> bool {
    with(|n| Ok(n.tick())).unwrap_or(false)
}
pub fn status() -> [u64; 22] {
    with(|n| {
        let c = n.card.as_ref().unwrap();
        let mut mac = [0; 8];
        mac[..6].copy_from_slice(&c.mac);
        Ok([
            1,
            n.link as u64,
            u64::from_le_bytes(mac),
            n.address as u64,
            n.prefix as u64,
            n.router as u64,
            n.dns,
            n.dhcp.is_some() as u64,
            n.expiry.saturating_sub(ms()).div_ceil(1000),
            c.rx.packets,
            c.rx.bytes,
            c.tx.packets,
            c.tx.bytes,
            c.losses(),
            c.tx.bad,
            n.refused,
            n.live as u64,
            n.memory() as u64,
            n.peak.max(n.memory()) as u64,
            0, // NetInfo.limit: no fixed socket quota
            c.rx.icmp_errors,
            c.rx.last_icmp,
        ])
    })
    .unwrap_or_default()
}
pub fn config(f: idle::Frame) -> Result {
    with(|n| {
        match f.rdi {
            1 => n.automatic(),
            2 => {
                let (addr, prefix, gw, dns) = (f.rsi as u32, f.rdx, f.r10 as u32, f.r8);
                if prefix > 32
                    || !valid(addr)
                    || (gw != 0
                        && (!valid(gw)
                            || gw == addr
                            || !Ipv4Cidr::new(ip(addr), prefix as u8).contains_addr(&ip(gw))))
                    || dns >> 48 != 0
                    || dns != 0 && !valid(dns as u32)
                {
                    return Err(EINVAL);
                }
                if let Some(h) = n.dhcp.take() {
                    n.set.remove(h);
                }
                n.configure(addr, prefix as u8, gw, dns, 0);
            }
            _ => return Err(EINVAL),
        }
        Ok(0)
    })
}
fn valid(x: u32) -> bool {
    (1..224).contains(&(x >> 24)) && x >> 24 != 127
}
