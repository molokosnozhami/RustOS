//! Native USB Live support. Only the BSP polls the bus. A topology
//! change retires the whole generation before any address is reused.
mod ehci;
mod hid;
mod host;
mod mass;
mod ohci;
mod protocol;
mod uhci;
mod xhci;
use crate::{
    fs::{self, Result},
    idle, live,
    memory::{Buffer, Owned},
    pci, Serial,
};
use core::{
    cell::UnsafeCell,
    fmt::Write,
    sync::atomic::{AtomicBool, Ordering::*},
};
use host::{Host, Pipe, Speed, PORTS};

#[derive(Default, Clone, Copy)]
enum Kind {
    #[default]
    None,
    Keyboard,
    Mouse,
    Disk,
}
#[derive(Default, Clone, Copy)]
struct Device {
    kind: Kind,
    id: [u8; 4],
    serial: [u8; 32],
    error: Option<&'static str>,
    unit: mass::Unit,
    hid: hid::State,
    endpoint: Pipe,
    interval: u8,
    matched: bool,
    speed: Option<Speed>,
}
fn fetch(
    h: &mut Host,
    p: usize,
    pipe: Pipe,
    ty: u8,
    index: u8,
    lang: u16,
    b: &mut [u8],
) -> Result<usize> {
    let len = b.len() as u16;
    h.control(
        p,
        pipe,
        [
            128,
            6,
            index,
            ty,
            lang as u8,
            (lang >> 8) as u8,
            len as u8,
            (len >> 8) as u8,
        ],
        b,
    )
}
fn enumerate(h: &mut Host, p: usize, d: &mut Device) -> Result<()> {
    let speed = h.reset_port(p)?;
    d.speed = Some(speed);
    let slow = speed == Speed::Low;
    let mut pipe = Pipe {
        slow,
        mps: speed.packet(),
        ..Pipe::default()
    };
    let mut desc = [0; 18];
    if fetch(h, p, pipe, 1, 0, 0, &mut desc[..8])? != 8
        || desc[0] != 18
        || desc[1] != 1
        || !match speed {
            Speed::Low => desc[7] == 8,
            Speed::Full => matches!(desc[7], 8 | 16 | 32 | 64),
            Speed::High => desc[7] == 64,
            Speed::Super => desc[7] == 9,
        }
    {
        return Err("bad USB device prefix");
    }
    if speed == Speed::Full {
        pipe.mps = desc[7] as u16;
    }
    h.address(p, &mut pipe)?;
    if fetch(h, p, pipe, 1, 0, 0, &mut desc)? != 18
        || desc[0] != 18
        || desc[1] != 1
        || desc[17] == 0
    {
        return Err("bad USB device descriptor");
    }
    d.id.copy_from_slice(&desc[8..12]);
    let mut cfg = [0u8; 512];
    if fetch(h, p, pipe, 2, 0, 0, &mut cfg[..9])? != 9 || cfg[0] != 9 || cfg[1] != 2 || cfg[5] == 0
    {
        return Err("bad USB configuration");
    }
    let len = u16::from_le_bytes([cfg[2], cfg[3]]) as usize;
    if !(9..=cfg.len()).contains(&len)
        || fetch(h, p, pipe, 2, 0, 0, &mut cfg[..len])? != len
        || cfg[0] != 9
        || cfg[1] != 2
        || cfg[5] == 0
        || u16::from_le_bytes([cfg[2], cfg[3]]) as usize != len
    {
        return Err("unsupported USB configuration size");
    }
    let mut offset = 9;
    let mut iface = 0;
    while offset < len {
        let n = cfg[offset] as usize;
        if n < 2 || n > len - offset {
            return Err("malformed USB descriptor");
        }
        let b = &cfg[offset..offset + n];
        if b[1] == 4 {
            if n < 9 {
                return Err("short USB interface");
            }
            if !matches!(d.kind, Kind::None) {
                break;
            }
            if b[3] == 0 {
                iface = b[2];
                d.kind = match (b[5], b[6], b[7]) {
                    (3, 1, 1) => Kind::Keyboard,
                    (3, 1, 2) => Kind::Mouse,
                    (8, 6, 80) if !slow => Kind::Disk,
                    _ => Kind::None,
                };
            }
        } else if b[1] == 5 {
            if n < 7 {
                return Err("short USB endpoint");
            }
            let ep = Pipe {
                endpoint: b[2],
                mps: u16::from_le_bytes([b[4], b[5]]),
                ..pipe
            };
            if b[2] & 0x70 != 0 || b[2] & 15 == 0 {
                return Err("invalid endpoint");
            }
            match d.kind {
                Kind::Keyboard | Kind::Mouse
                    if b[3] & 3 == 3
                        && b[2] & 128 != 0
                        && b[6] != 0
                        && (1..=64).contains(&ep.mps)
                        && (!slow || ep.mps <= 8)
                        && (!matches!(speed, Speed::High | Speed::Super) || b[6] <= 16) =>
                {
                    d.endpoint = ep;
                    d.interval = b[6]
                }
                Kind::Disk if b[3] & 3 == 2 && speed.bulk(ep.mps) => {
                    if b[2] & 128 != 0 {
                        d.unit.input = ep
                    } else {
                        d.unit.output = ep
                    }
                }
                _ => (),
            }
        }
        offset += n;
    }
    if desc[16] != 0 {
        let mut b = [0; 64];
        if fetch(h, p, pipe, 3, 0, 0, &mut b[..4])? == 4 && b[1] == 3 {
            let lang = u16::from_le_bytes([b[2], b[3]]);
            let n = fetch(h, p, pipe, 3, desc[16], lang, &mut b)?;
            if n >= 2 && b[1] == 3 && b[0] as usize == n && n % 2 == 0 {
                for (out, ch) in d.serial.iter_mut().zip(b[2..n].as_chunks::<2>().0) {
                    *out = if ch[1] == 0 && ch[0].is_ascii_graphic() {
                        ch[0]
                    } else {
                        b'?'
                    };
                }
            }
        }
    }
    h.control(p, pipe, [0, 9, cfg[5], 0, 0, 0, 0, 0], &mut [])?;
    match d.kind {
        Kind::Keyboard | Kind::Mouse if d.interval != 0 => {
            h.configure(p, &[d.endpoint], d.interval)?;
            h.control(p, pipe, [0x21, 11, 0, 0, iface, 0, 0, 0], &mut [])?;
            Serial.write_str(if matches!(d.kind, Kind::Mouse) {
                "USB HID mouse\r\n"
            } else {
                "USB HID keyboard\r\n"
            });
        }
        Kind::Disk if d.unit.input.mps != 0 && d.unit.output.mps != 0 => {
            h.configure(p, &[d.unit.input, d.unit.output], 0)?;
            d.unit.identify(h, p)?;
            if d.unit.count > 128 {
                let mut header = [0; 512];
                d.unit.read(h, p, 128, &mut header)?;
                d.matched = &header == live::header() && base() + length() <= d.unit.count;
            }
            Serial.write_str(if d.matched {
                "USB storage: Live data verified RO\r\n"
            } else {
                "USB storage: different media, not mounted\r\n"
            });
        }
        _ => return Err("unsupported USB class/endpoints"),
    }
    Ok(())
}
fn base() -> u64 {
    129 + live::word(8) as u64
}
fn length() -> u64 {
    u64::from_le_bytes(live::header()[40..48].try_into().unwrap())
}

struct Bus {
    h: Host,
    controller: pci::Device,
    devices: Buffer<Device, { PORTS + 1 }>,
    next: Option<Owned<Bus>>,
    error: Option<&'static str>,
    generation: usize,
    last: u64,
}
struct Root(UnsafeCell<Result<Owned<Bus>>>);
unsafe impl Sync for Root {}
static ROOT: Root = Root(UnsafeCell::new(Err("USB not running")));
static BUSY: AtomicBool = AtomicBool::new(false);
pub static KEYBOARD: AtomicBool = AtomicBool::new(false);
pub static MOUSE: AtomicBool = AtomicBool::new(false);
pub static ENABLED: AtomicBool = AtomicBool::new(false);
fn with<R>(f: impl FnOnce(&mut Bus) -> Result<R>) -> Result<R> {
    if BUSY.swap(true, Acquire) {
        return Err("USB busy");
    }
    let result = unsafe { &mut *ROOT.0.get() }
        .as_mut()
        .map_err(|e| *e)
        .and_then(|b| f(b));
    BUSY.store(false, Release);
    result
}
pub fn init() {
    // Called once by the BSP, before polling is enabled.
    let result = start();
    if let Err(e) = &result {
        let _ = writeln!(
            Serial,
            "USB: {e}; BIOS seed still usable via PS/2 or COM1\r"
        );
    }
    let poll = result.is_ok();
    unsafe { *ROOT.0.get() = result }
    ENABLED.store(poll, Release);
}
fn start() -> Result<Owned<Bus>> {
    let mut first: Option<Owned<Bus>> = None;
    let mut reason = "no supported USB controller";
    // Route ports before starting the companion controllers. Keep the
    // same ordering on rescan; never select a disk by controller order.
    for family in [32, 48, 16, 0] {
        pci::find(|d| {
            if (d.class, d.subclass, d.prog_if) != (12, 3, family) {
                return false;
            }
            match Bus::new(*d) {
                Ok(mut node) => {
                    node.restart();
                    let mut link = &mut first;
                    while let Some(b) = link {
                        link = &mut b.next
                    }
                    *link = Some(node);
                }
                Err(e) => {
                    reason = e;
                    let _ = writeln!(
                        Serial,
                        "USB PCI {:02x}:{:02x}.{}: {e}\r",
                        d.bus, d.slot, d.function
                    );
                }
            }
            false
        });
    }
    let mut root = first.ok_or(reason)?;
    root.update_inputs();
    Ok(root)
}
pub fn ready() -> Result<()> {
    with(|root| {
        let mut online = false;
        root.each(|b| online |= b.h.online());
        if online {
            Ok(())
        } else {
            Err(root.error.unwrap_or("USB offline"))
        }
    })
}
impl Bus {
    fn new(controller: pci::Device) -> Result<Owned<Self>> {
        // Each Host owns its DMA pages. Allocation may still fail here;
        // do not publish any descriptor until Owned and the buffers exist.
        // Once started, the bus stays in ROOT, including on halt failure.
        let devices = Buffer::filled(Device::default())?;
        let h = Host::new(controller)?;
        Owned::new(Self {
            h,
            controller,
            devices,
            error: None,
            generation: 0,
            last: 0,
            next: None,
        })
    }
    fn each(&mut self, mut f: impl FnMut(&mut Bus)) {
        let mut link = Some(self);
        while let Some(b) = link {
            f(b);
            link = b.next.as_deref_mut()
        }
    }
    fn update_inputs(&mut self) {
        let (mut keyboard, mut mouse) = (false, false);
        self.each(|b| {
            if !b.h.online() {
                return;
            }
            for d in &b.devices[1..=b.h.ports()] {
                if d.error.is_none() && d.interval != 0 {
                    keyboard |= matches!(d.kind, Kind::Keyboard);
                    mouse |= matches!(d.kind, Kind::Mouse);
                }
            }
        });
        KEYBOARD.store(keyboard, Release);
        MOUSE.store(mouse, Release);
    }
    fn matching(&mut self) -> Result<(&mut Bus, usize)> {
        let mut found = None;
        let mut link = Some(&*self);
        let mut index = 0;
        while let Some(b) = link {
            if b.h.online() {
                if b.h.changed() {
                    return Err("USB offline; rescan");
                }
                for (p, d) in b.devices.iter().enumerate() {
                    if d.matched && d.error.is_none() && found.replace((index, p)).is_some() {
                        return Err("ambiguous USB Live copies");
                    }
                }
            }
            link = b.next.as_deref();
            index += 1;
        }
        let (i, p) = found.ok_or("no matching USB Live data")?;
        let mut b = self;
        for _ in 0..i {
            b = b.next.as_deref_mut().unwrap()
        }
        Ok((b, p))
    }
    fn release_inputs(&mut self) {
        for d in self.devices.iter_mut() {
            d.hid.release()
        }
    }
    fn restart(&mut self) {
        crate::install::changed();
        self.release_inputs();
        self.generation += 1;
        self.devices.fill(Device::default());
        let h = &mut self.h;
        self.error = None;
        if let Err(e) = h.reset() {
            self.error = Some(e);
            Serial.write_str(e);
            Serial.write_str("\r\n");
            return;
        }
        for (p, d) in self.devices[..=h.ports()].iter_mut().enumerate().skip(1) {
            if !h.connected(p) {
                continue;
            }
            if let Err(e) = enumerate(h, p, d) {
                let _ = writeln!(Serial, "USB port {}: {}\r", p, e);
                if matches!(h, Host::E(ehci) if ehci.port(p) & 0x2000 != 0) {
                    // Handed off to UHCI/OHCI. Do not disable the new owner's port.
                    continue;
                }
                d.error = Some(e);
                h.disable(p);
                if h.pending() & 1 != 0 {
                    self.error = Some(e);
                    let _ = h.halt();
                    return;
                }
            }
        }
        // Build shorter-period branches first. EHCI bInterval is an
        // exponent in microframes; OHCI and UHCI use millisecond counts.
        for order in 0..=10 {
            for (p, d) in self.devices[..=h.ports()].iter().enumerate().skip(1) {
                if d.error.is_some() || d.interval == 0 || h.schedule_order(d.interval) != order {
                    continue;
                }
                h.periodic(p, d.endpoint, d.interval);
            }
        }
        h.enable_periodic();
        let _ = writeln!(
            Serial,
            "{} generation={} ports={}\r",
            h.name(),
            self.generation,
            h.ports()
        );
    }
    fn poll(&mut self) -> Result<()> {
        if self.last == idle::now() {
            return Ok(());
        }
        self.last = idle::now();
        if !self.h.online() {
            return Ok(());
        }
        if self.h.changed() {
            self.restart();
            return Ok(());
        }
        self.h.reap()?;
        for p in 1..=self.h.ports() {
            let d = &mut self.devices[p];
            if d.interval == 0 || d.error.is_some() {
                continue;
            }
            let mut r = [0; 8];
            let n = self.h.interrupt(p, &mut r)?;
            d.hid.process(d.kind, r, n);
        }
        Ok(())
    }
}
pub fn poll() {
    if ENABLED.load(Acquire) {
        let _ = with(|root| {
            let mut changed = false;
            root.each(|b| {
                let previous = b.generation;
                if let Err(e) = b.poll() {
                    b.error = Some(e);
                    let _ = b.h.halt();
                    b.release_inputs();
                    let _ = writeln!(Serial, "USB halted: {e}; fallback PS/2 or COM1\r");
                    changed = true;
                }
                changed |= previous != b.generation;
            });
            if changed {
                root.update_inputs()
            }
            Ok(())
        });
    }
}

pub fn report(out: &mut impl Write, full: bool) {
    if let Err(e) = with(|root| {
        root.each(|b| {
            let h = &b.h;
            let c = b.controller;
            let _ = writeln!(
                out,
                "USB controller PCI {:02x}:{:02x}.{}",
                c.bus, c.slot, c.function
            );
            let _ = writeln!(
                out,
                "{}: online={} generation={} DMA={}KiB done={} pending_io={} HID_armed={} {}",
                h.name(),
                h.online(),
                b.generation,
                h.kib(),
                h.completed(),
                h.pending() & 1,
                (h.pending() >> 1).count_ones(),
                b.error.unwrap_or("")
            );
            for (p, d) in b.devices[..=h.ports()].iter().enumerate().skip(1) {
                let name = match d.kind {
                    Kind::Keyboard => "keyboard",
                    Kind::Mouse => "mouse",
                    Kind::Disk => "storage",
                    Kind::None => "unknown",
                };
                if !h.connected(p) {
                    continue;
                }
                let _ = write!(
                    out,
                    "USB port={} {} {:02x}{:02x}:{:02x}{:02x} ",
                    p, name, d.id[1], d.id[0], d.id[3], d.id[2]
                );
                if let Some(e) = d.error {
                    let _ = write!(out, "failed: {e} ");
                }
                if let Some(speed) = d.speed {
                    let label = match speed {
                        Speed::Low => "low",
                        Speed::Full => "full",
                        Speed::High => "high",
                        Speed::Super => "super",
                    };
                    let _ = write!(out, "speed={label} ");
                }
                if matches!(d.kind, Kind::Disk) {
                    let u = &d.unit;
                    let _ = write!(
                        out,
                        "sector={} count={} removable={} model=",
                        u.sector, u.count, u.removable
                    );
                    for c in u.model {
                        let _ = out.write_char(if c.is_ascii_graphic() { c as char } else { ' ' });
                    }
                    let _ = write!(
                        out,
                        " {}",
                        if d.matched {
                            "Live header match RO"
                        } else {
                            "unselected"
                        }
                    );
                } else {
                    let _ = write!(out, "reports={}", d.hid.reports);
                }
                if d.serial[0] == 0 {
                    let _ = write!(out, " serial=n/a");
                } else if full {
                    let _ = write!(
                        out,
                        " serial={}",
                        core::str::from_utf8(&d.serial)
                            .unwrap_or("")
                            .trim_matches('\0')
                    );
                } else {
                    let _ = write!(out, " serial=hidden");
                }
                let _ = writeln!(out);
            }
        });
        Ok(())
    }) {
        let _ = writeln!(out, "{e}; fallback PS/2 or COM1");
    }
}
// The kit is the immutable prefix on the *physical* USB device. Never
// install files from the editable Live overlay or from user-provided paths.
pub fn kit<R>(f: impl FnOnce(&mut &mut mass::ReadOnly<'_>) -> Result<R>) -> Result<R> {
    with(|root| {
        let (b, p) = root.matching()?;
        let mut cache = Buffer::<u8, { host::BYTES }>::filled(0)?;
        let sectors = b.devices[p].unit.count;
        let mut disk = mass::ReadOnly {
            h: &mut b.h,
            unit: &mut b.devices[p].unit,
            port: p,
            base: 0,
            sectors,
            cache: &mut cache[..],
            first: u64::MAX,
            reads: 0,
        };
        let result = f(&mut &mut disk);
        if b.h.pending() & 1 != 0 || b.h.changed() {
            b.restart();
            root.update_inputs();
            return Err("USB kit disconnected or timed out");
        }
        result
    })
}
pub fn command(
    out: &mut impl Write,
    root: Option<&mut fs::Volume<crate::storage::Disk>>,
    args: &[u8],
) -> Result<()> {
    let mut fields = args
        .split(u8::is_ascii_whitespace)
        .filter(|a| !a.is_empty());
    let op = fields.next().unwrap_or_default();
    if op.is_empty() {
        report(out, false);
        return Ok(());
    }
    if op == b"rescan" {
        return with(|b| {
            b.each(Bus::restart);
            b.update_inputs();
            Ok(())
        });
    }
    let path = fields
        .next()
        .unwrap_or(if op == b"ls" { b"/" } else { b"/control.txt" });
    let dest = fields.next();
    if !matches!(op, b"cat" | b"check" | b"ls" | b"get")
        || (op == b"get") != dest.is_some()
        || fields.next().is_some()
    {
        return Err("usb [ls PATH | cat PATH | check PATH | get PATH NEW | rescan]");
    }
    with(|fleet| {
        let (b, p) = fleet.matching()?;
        let mut cache = Buffer::<u8, { host::BYTES }>::filled(0)?;
        let _ = writeln!(out, "USB read port={} generation={} RO", p, b.generation);
        let mut disk = mass::ReadOnly {
            h: &mut b.h,
            unit: &mut b.devices[p].unit,
            port: p,
            base: base(),
            sectors: length(),
            cache: &mut cache[..],
            first: u64::MAX,
            reads: 0,
        };
        let result = read_file(&mut disk, out, root, op, path, dest);
        let reads = disk.reads;
        if let Err(e) = result {
            if b.h.pending() & 1 != 0 || b.h.changed() {
                b.restart();
                fleet.update_inputs()
            }
            return Err(e);
        }
        let _ = writeln!(out, "USB READ(10) requests={reads}");
        Ok(())
    })
}
fn read_file(
    disk: &mut mass::ReadOnly<'_>,
    out: &mut impl Write,
    root: Option<&mut fs::Volume<crate::storage::Disk>>,
    op: &[u8],
    path: &[u8],
    dest: Option<&[u8]>,
) -> Result<()> {
    let mut v = fs::Volume::mount_read_only(disk)?;
    if op == b"ls" {
        return v.ls(path, |name, dir, size| {
            let _ = writeln!(
                out,
                "{}{} {}",
                core::str::from_utf8(name).unwrap_or("?"),
                if dir { "/" } else { "" },
                size
            );
        });
    }
    let (_, length, is_dir) = v.metadata(path)?;
    if is_dir {
        return Err("not a file");
    }
    let (mut n, mut sum) = (0, 0);
    if let Some(target) = dest {
        let root = root.ok_or("no RAM root")?;
        match root.metadata(target) {
            Ok(_) => return Err("destination exists"),
            Err(fs::MISSING) => (),
            Err(e) => return Err(e),
        }
        let mut file = v.open_cursor(path)?;
        root.replace_stream(target, length, |_, mut buf| {
            while !buf.is_empty() {
                let chunk = file.chunk(&mut v, n)?;
                let k = buf.len().min(chunk.len());
                buf[..k].copy_from_slice(&chunk[..k]);
                sum = fs::crc_more(sum, &chunk[..k]);
                n += k;
                buf = &mut buf[k..];
            }
            Ok(())
        })?;
    } else {
        v.read(path, |chunk| {
            if op == b"cat" {
                for &byte in chunk {
                    let _ = out.write_char(
                        if byte.is_ascii_graphic() || matches!(byte, b' ' | b'\n' | b'\t') {
                            byte as char
                        } else {
                            '.'
                        },
                    );
                }
            }
            sum = fs::crc_more(sum, chunk);
            n += chunk.len();
            Ok(())
        })?;
    }
    if n != length {
        return Err("short file");
    }
    let _ = writeln!(out, "bytes={n} crc32={sum:08x}");
    Ok(())
}
