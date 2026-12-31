//! One synchronous drive and one DMA slot. IRQs never touch this driver.
use crate::fs::{Blocks, Result, Sector, LBA48_SECTORS, VOLUME};
use crate::{inb, inw, outb, outw, pci};
use core::ptr::{addr_of_mut, read_volatile, write_volatile};
use core::sync::atomic::{fence, Ordering};

const IO: &str = "disk I/O failed";
// A fixed poll count is not a time limit: a stalled host flush can take
// longer than a million emulated port reads. Keep the loader's spin bound
// and a fallback for a stopped PIT, but in the kernel use elapsed ticks.
// Never reissue a command: a delayed write may have already reached disk.
struct PollBudget {
    remaining: usize,
    #[cfg(not(loader))]
    start: u64,
    #[cfg(not(loader))]
    last: u64,
}
impl PollBudget {
    const BATCH: usize = 1_000_000;
    fn new() -> Self {
        Self {
            remaining: Self::BATCH,
            #[cfg(not(loader))]
            start: crate::idle::now(),
            #[cfg(not(loader))]
            last: 0,
        }
    }
    fn more(&mut self) -> bool {
        if self.remaining > 0 {
            self.remaining -= 1;
            return true;
        }
        #[cfg(not(loader))]
        {
            let ticks = crate::idle::now().wrapping_sub(self.start);
            if ticks > self.last && ticks < 5000 / crate::idle::TICK_MS {
                // A hard bound remains even if interrupts stop after the
                // first batch. Charge every extension to a new timer tick.
                self.last = ticks;
                self.remaining = Self::BATCH;
                return true;
            }
        }
        false
    }
}

// The DMA areas must keep their offsets and stay below 4 GiB.
#[repr(C, align(1024))]
struct Workspace {
    list: [u8; 1024],
    fis: [u8; 256],
    table: [u8; 256],
    data: Sector,
}
static mut DMA: Workspace = Workspace {
    list: [0; 1024],
    fis: [0; 256],
    table: [0; 256],
    data: [0; 512],
};

pub struct Disk {
    offset: u64,
    limit: u64,
    raw: bool,
    pub(crate) identity: u32,
    pub(crate) virtual_capacity: Option<u64>,
    completed: Option<fn()>,
    bus: Bus,
    sectors: u64,
    extended: bool,
}

enum Bus {
    Ide(u8),
    Ahci(usize),
    #[cfg(not(loader))]
    Ram(Ram),
}

#[cfg(not(loader))]
struct Ram {
    base: crate::live::Seed,
    pages: crate::memory::Slots<crate::memory::Pages, 64>,
    dirty: usize,
}
#[cfg(not(loader))]
pub static OVERLAY: core::sync::atomic::AtomicUsize = core::sync::atomic::AtomicUsize::new(0);

#[cfg(not(loader))]
pub fn ram() -> Result<Disk> {
    let base = crate::live::Seed::from_bios()?;
    Ok(Disk {
        offset: 0,
        limit: base.capacity(),
        raw: false,
        identity: 0,
        virtual_capacity: None,
        completed: None,
        sectors: base.capacity(),
        extended: false,
        bus: Bus::Ram(Ram {
            base,
            pages: crate::memory::Slots::new([None, None, None]),
            dirty: 0,
        }),
    })
}
#[cfg(not(loader))]
impl Ram {
    fn issue(&mut self, lba: u64, req: Request) -> Result<()> {
        use crate::memory::{Pages, PAGE};
        let index = lba as usize / 8;
        let offset = lba as usize % 8 * 512;
        if matches!(req, Request::Flush) {
            return Ok(());
        }
        if self.pages.get(index).is_none() {
            if let Request::Read(data) = req {
                return self.base.read(lba, data);
            }
            let slot = self.pages.reserve_at(index)?;
            let page = Pages::new(1)?;
            if index * PAGE < self.base.len {
                unsafe {
                    core::ptr::copy_nonoverlapping(
                        (self.base.start + index * PAGE) as *const u8,
                        page.physical().0 as *mut u8,
                        PAGE,
                    )
                }
            }
            self.pages.insert(slot, page);
            self.dirty += PAGE;
            OVERLAY.store(self.dirty + self.pages.allocated_bytes(), Ordering::Relaxed);
        }
        let p = (self.pages.get(index).unwrap().physical().0 + offset) as *mut Sector;
        match req {
            Request::Read(data) => unsafe { *data = p.read() },
            Request::Write(data) => unsafe { p.write(*data) },
            _ => return Err(IO),
        }
        Ok(())
    }
}

enum Request<'a> {
    Identify(&'a mut Sector),
    Read(&'a mut Sector),
    Write(&'a Sector),
    Flush,
}

pub fn abar(c: &pci::Device) -> Option<usize> {
    if (c.subclass, c.prog_if) != (6, 1) {
        return None;
    }
    let bar = c.read32(0x24);
    (bar & 7 == 0 && bar & !15 != 0).then_some((bar & !15) as usize)
}

pub(crate) fn identify(c: pci::Device, id: u8) -> Result<(Disk, Sector)> {
    let bus = match (c.subclass, c.prog_if) {
        (1, mode) if id < 4 && mode & (if id < 2 { 1 } else { 4 }) == 0 => Bus::Ide(id),
        (6, 1) => {
            let bar = c.read32(0x24);
            if bar & 7 != 0 || bar & !15 == 0 {
                return Err("unsupported AHCI BAR");
            }
            c.enable_memory_and_bus_mastering();
            Bus::Ahci(unsafe { init_ahci((bar & !15) as usize, id)? })
        }
        _ => return Err("unsupported storage controller"),
    };
    let result = identify_geometry(&bus);
    if result.is_err() {
        if let Bus::Ahci(port) = bus {
            if !unsafe { stop_engine(port) } {
                return Err("cannot stop AHCI DMA");
            }
        }
    }
    let (sector, sectors, extended) = result?;
    let disk = Disk {
        offset: 0,
        limit: sectors,
        raw: false,
        identity: crate::fs::crc(&sector[20..94]),
        virtual_capacity: None,
        completed: None,
        bus,
        sectors,
        extended,
    };
    Ok((disk, sector))
}
fn identify_geometry(bus: &Bus) -> Result<(Sector, u64, bool)> {
    let mut sector = [0; 512];
    unsafe {
        match *bus {
            Bus::Ide(port) => ata(port, 0, Request::Identify(&mut sector), false)?,
            Bus::Ahci(port) => ahci(port, 0, Request::Identify(&mut sector))?,
            #[cfg(not(loader))]
            Bus::Ram(_) => unreachable!(),
        }
    }
    let word = |i: usize| u16::from_le_bytes([sector[2 * i], sector[2 * i + 1]]);
    let extended = word(83) & 0xc400 == 0x4400;
    if word(106) & 0xd000 == 0x5000 && (word(117) != 256 || word(118) != 0) {
        return Err("unsupported logical sector size");
    }
    let sectors = if extended {
        u64::from_le_bytes(sector[200..208].try_into().unwrap())
    } else {
        if matches!(bus, Bus::Ahci(_)) {
            return Err("SATA requires LBA48");
        }
        u32::from_le_bytes(sector[120..124].try_into().unwrap()).min(1 << 28) as u64
    };
    if sectors == 0 || sectors > LBA48_SECTORS {
        return Err("invalid device capacity");
    }
    Ok((sector, sectors, extended))
}
pub(crate) fn ports(c: pci::Device) -> core::ops::Range<u8> {
    0..if c.subclass == 1 { 4 } else { 32 }
}
pub fn probe(c: Option<pci::Device>) -> Result<Disk> {
    let c = c.ok_or("no unique storage controller")?;
    let mut selected = None;
    // The old layout has no unique firmware token. Never break ties by
    // PCI/port order, even when two images have the same second sector.
    for id in ports(c) {
        match identify(c, id) {
            Ok((disk, _)) => {
                disk.shutdown()?;
                if selected.replace(id).is_some() {
                    return Err("ambiguous boot disks");
                }
            }
            Err("no SATA drive") => continue,
            Err(IO) if c.subclass == 1 => continue,
            Err(e) => return Err(e),
        }
    }
    let id = selected.ok_or("no supported drive")?;
    let (mut disk, mut sector) = identify(c, id)?;
    #[cfg(not(loader))]
    unsafe {
        core::ptr::addr_of_mut!(IDENTIFIED).write(Some((id, sector)))
    };
    disk.read(1, &mut sector)?;
    // The BIOS copy of the first loader sector remains read-only in memory.
    // This detects mismatches, not identical copies on multiple drives.
    let entry = 0x10000 as *const u8;
    if !sector
        .iter()
        .enumerate()
        .all(|(i, b)| unsafe { *b == read_volatile(entry.add(i)) })
    {
        return Err("LBA 1 differs from boot image");
    }
    Ok(disk)
}

impl Disk {
    // Views are used synchronously on the BSP; no port reinitialisation.
    pub(crate) fn view(&self, offset: u64, limit: u64, raw: bool) -> Result<Self> {
        let bus = match self.bus {
            Bus::Ide(i) => Bus::Ide(i),
            Bus::Ahci(a) => Bus::Ahci(a),
            #[cfg(not(loader))]
            Bus::Ram(_) => return Err("RAM is not an installation target"),
        };
        if offset > self.sectors || limit > self.sectors - offset || (raw && offset != 0) {
            return Err("bad disk extent");
        }
        Ok(Self {
            bus,
            offset,
            limit,
            raw,
            sectors: self.sectors,
            extended: self.extended,
            completed: None,
            identity: self.identity,
            virtual_capacity: None,
        })
    }
    pub(crate) fn physical(&self) -> u64 {
        self.sectors
    }
    pub fn on_complete(&mut self, f: fn()) {
        self.completed = Some(f);
    }
    // Do not hand a running DMA engine to the kernel.
    #[allow(dead_code)]
    pub fn shutdown(self) -> Result<()> {
        if let Bus::Ahci(port) = self.bus {
            if !unsafe { stop_engine(port) } {
                return Err("cannot stop AHCI DMA");
            }
        }
        Ok(())
    }

    pub fn status(&self) -> &'static str {
        match self.bus {
            Bus::Ide(_) => "ATA/IDE - verified 512 bytes at LBA 1\n",
            Bus::Ahci(_) => "SATA/AHCI - verified 512 bytes at LBA 1\n",
            #[cfg(not(loader))]
            Bus::Ram(_) => "USB Live: BIOS seed + RAM overlay. Changes LOST on power off!\n",
        }
    }

    fn issue(&mut self, lba: u64, request: Request) -> Result<()> {
        #[cfg(not(loader))]
        if crate::live::mode() != 0
            && !self.raw
            && !matches!(self.bus, Bus::Ram(_))
            && matches!(request, Request::Write(_) | Request::Flush)
        {
            return Err("internal disk locked in Live");
        }
        if lba >= self.sectors {
            return Err("sector out of range");
        }
        #[cfg(not(loader))]
        let operation = match request {
            Request::Identify(_) => "identify",
            Request::Read(_) => "read",
            Request::Write(_) => "write",
            Request::Flush => "flush",
        };
        let result = unsafe {
            match self.bus {
                Bus::Ide(port) => ata(port, lba, request, self.extended),
                Bus::Ahci(port) => ahci(port, lba, request),
                #[cfg(not(loader))]
                Bus::Ram(ref mut ram) => ram.issue(lba, request),
            }
        };
        #[cfg(not(loader))]
        if let Err(reason) = result {
            use core::fmt::Write;
            let _ = write!(
                crate::Serial,
                "storage: {operation} lba={lba}: {reason}\r\n"
            );
        }
        if result.is_ok() {
            if let Some(f) = self.completed {
                f();
            }
        }
        result
    }
}

impl Blocks for Disk {
    #[cfg(not(loader))]
    fn seal_batch(&self, pages: &mut [crate::fs::Sector]) {
        let base = pages.as_mut_ptr() as usize;
        let len = pages.len();
        crate::smp::parallel(len / 2, |lane, n| {
            for i in (lane..len).step_by(n) {
                // Disjoint indices and synchronous join before device I/O.
                unsafe { crate::fs::seal(&mut *(base as *mut crate::fs::Sector).add(i)) }
            }
        });
    }
    fn capacity(&self) -> u64 {
        self.virtual_capacity.unwrap_or(self.limit)
    }
    fn read(&mut self, lba: u64, data: &mut Sector) -> Result<()> {
        if lba >= self.limit {
            return Err("outside disk view");
        }
        self.issue(self.offset + lba, Request::Read(data))
    }
    fn write(&mut self, lba: u64, data: &Sector) -> Result<()> {
        if self.virtual_capacity.is_some() {
            return Err("read-only system");
        }
        // Bootloader and volume marker are immutable in the guest.
        if lba >= self.limit {
            return Err("outside disk view");
        }
        if !self.raw && lba <= VOLUME {
            return Err("protected sector");
        }
        self.issue(self.offset + lba, Request::Write(data))
    }
    fn flush(&mut self) -> Result<()> {
        self.issue(0, Request::Flush)
    }
}

unsafe fn ata_wait(base: u16, data_ready: bool) -> Result<()> {
    for _ in 0..4 {
        inb(base + 0x206);
    }
    let mut budget = PollBudget::new();
    while budget.more() {
        let status = inb(base + 7);
        if status & 0x80 == 0 {
            if status == 0 || status & 0x21 != 0 {
                return Err(IO);
            }
            if (status & 8 != 0) == data_ready {
                return Ok(());
            }
        }
        core::hint::spin_loop();
    }
    Err("ATA timeout")
}

unsafe fn ata(id: u8, lba: u64, request: Request, extended: bool) -> Result<()> {
    let base = if id < 2 { 0x1f0 } else { 0x170 };
    // LBA48 writes the high-order task-file registers first.
    let identify = matches!(request, Request::Identify(_));
    let head = if identify {
        0xa0
    } else if extended {
        0xe0
    } else {
        0xe0 | ((lba >> 24) as u8 & 15)
    };
    outb(base + 6, head | ((id & 1) << 4));
    if identify {
        for _ in 0..4 {
            inb(base + 0x206);
        }
        if matches!(inb(base + 7), 0 | 255) {
            return Err(IO);
        }
    } else {
        ata_wait(base, false)?;
    }
    if matches!(request, Request::Flush) {
        outb(base + 7, if extended { 0xea } else { 0xe7 });
        return ata_wait(base, false);
    }
    if extended {
        outb(base + 1, 0);
        outb(base + 2, 0);
        outb(base + 3, (lba >> 24) as u8);
        outb(base + 4, (lba >> 32) as u8);
        outb(base + 5, (lba >> 40) as u8);
    }
    outb(base + 1, 0);
    outb(base + 2, (!identify) as u8);
    outb(base + 3, lba as u8);
    outb(base + 4, (lba >> 8) as u8);
    outb(base + 5, (lba >> 16) as u8);
    let opcode = match request {
        Request::Identify(_) => 0xec,
        Request::Write(_) if extended => 0x34,
        Request::Write(_) => 0x30,
        _ if extended => 0x24,
        _ => 0x20,
    };
    outb(base + 7, opcode);
    ata_wait(base, true)?;
    match request {
        Request::Identify(buf) | Request::Read(buf) => {
            for pair in buf.as_chunks_mut::<2>().0 {
                *pair = inw(base).to_le_bytes();
            }
        }
        Request::Write(buf) => {
            for pair in buf.as_chunks::<2>().0 {
                outw(base, u16::from_le_bytes(*pair));
            }
        }
        Request::Flush => unreachable!(),
    }
    ata_wait(base, false)
}

unsafe fn init_ahci(base: usize, id: u8) -> Result<usize> {
    let ghc = mmio_read32(base, 4);
    mmio_write32(base, 4, (ghc | (1 << 31)) & !3);
    let implemented = mmio_read32(base, 0x0c);
    let id = id as usize;
    if implemented & (1 << id) == 0 {
        return Err("no SATA drive");
    }
    let port = base + 0x100 + id * 0x80;
    if mmio_read32(port, 0x28) & 15 != 3 || !matches!(mmio_read32(port, 0x24), 0x101 | 0xffffffff) {
        return Err("no SATA drive");
    }
    if !stop_engine(port) || mmio_read32(port, 0x34) | mmio_read32(port, 0x38) != 0 {
        return Err("AHCI port busy");
    }
    mmio_write32(port, 0x14, 0);
    #[cfg(not(loader))]
    if mmio_read32(port, 0x30) & ((1 << 16) | (1 << 26)) != 0 {
        crate::install::changed();
    }
    mmio_write32(port, 0x30, u32::MAX);
    mmio_write32(port, 0x00, addr_of_mut!(DMA.list) as u32);
    mmio_write32(port, 0x04, 0);
    mmio_write32(port, 0x08, addr_of_mut!(DMA.fis) as u32);
    mmio_write32(port, 0x0c, 0);
    start_engine(port);
    Ok(port)
}

unsafe fn ahci(port: usize, lba: u64, request: Request) -> Result<()> {
    if !wait_clear(port, 0x20, 0x88) || mmio_read32(port, 0x38) != 0 {
        return Err("AHCI port busy");
    }
    let table = addr_of_mut!(DMA.table).cast::<u8>();
    let header = addr_of_mut!(DMA.list).cast::<u32>();
    let bounce = addr_of_mut!(DMA.data);
    let (cmd, flags, bytes) = match request {
        Request::Identify(_) => (0xec, 1 << 16, 512),
        Request::Read(_) => (0x25, 1 << 16, 512),
        Request::Write(buf) => {
            bounce.write_volatile(*buf);
            (0x35, (1 << 16) | (1 << 6), 512)
        }
        Request::Flush => (0xea, 0, 0),
    };
    header.write_volatile(5 | flags);
    header.add(1).write_volatile(0);
    header.add(2).write_volatile(table as u32);
    // Host-to-device FIS, one PRDT entry for reads/writes. All unused
    // high addresses and reserved fields start zero and are never changed.
    table.write_volatile(0x27);
    table.add(1).write_volatile(0x80);
    table.add(2).write_volatile(cmd);
    table
        .add(4)
        .cast::<u32>()
        .write_volatile((lba as u32 & 0xffffff) | 0x40000000);
    table
        .add(8)
        .cast::<u32>()
        .write_volatile((lba >> 24) as u32);
    table.add(12).write_volatile((bytes != 0) as u8);
    table.add(0x80).cast::<u32>().write_volatile(bounce as u32);
    table.add(0x8c).cast::<u32>().write_volatile(511);
    mmio_write32(port, 0x10, u32::MAX);
    fence(Ordering::Release);
    mmio_write32(port, 0x38, 1);
    if !wait_clear(port, 0x38, 1) {
        return Err("AHCI timeout");
    }
    fence(Ordering::Acquire);
    if mmio_read32(port, 0x10) & 0x78000000 != 0
        || mmio_read32(port, 0x20) & 0x21 != 0
        || header.add(1).read_volatile() != bytes
    {
        return Err(IO);
    }
    if let Request::Read(buf) | Request::Identify(buf) = request {
        *buf = bounce.read_volatile();
    }
    Ok(())
}

unsafe fn wait_clear(port: usize, register: usize, mask: u32) -> bool {
    let mut budget = PollBudget::new();
    while budget.more() {
        if mmio_read32(port, register) & mask == 0 {
            return true;
        }
        core::hint::spin_loop();
    }
    false
}

unsafe fn stop_engine(port: usize) -> bool {
    mmio_write32(port, 0x18, mmio_read32(port, 0x18) & !0x01);
    if !wait_clear(port, 0x18, 0x8000) {
        return false;
    }
    mmio_write32(port, 0x18, mmio_read32(port, 0x18) & !0x10);
    wait_clear(port, 0x18, 0x4000)
}

unsafe fn start_engine(port: usize) {
    let mut command = mmio_read32(port, 0x18);
    command |= 0x10;
    mmio_write32(port, 0x18, command);
    command |= 0x01;
    mmio_write32(port, 0x18, command);
}

unsafe fn mmio_read32(base: usize, offset: usize) -> u32 {
    read_volatile((base + offset) as *const u32)
}

unsafe fn mmio_write32(base: usize, offset: usize, value: u32) {
    write_volatile((base + offset) as *mut u32, value);
}

#[cfg(not(loader))]
static mut IDENTIFIED: Option<(u8, Sector)> = None;

#[cfg(not(loader))]
pub(crate) fn describe(out: &mut impl core::fmt::Write, port: u8, info: &Sector, full: bool) {
    let text = |out: &mut dyn core::fmt::Write, start: usize, end: usize| {
        for i in start..end {
            let b = info[i ^ 1];
            let _ = out.write_char(if b.is_ascii_graphic() { b as char } else { ' ' });
        }
    };
    let n = if u16::from_le_bytes([info[166], info[167]]) & 0xc400 == 0x4400 {
        u64::from_le_bytes(info[200..208].try_into().unwrap())
    } else {
        u32::from_le_bytes(info[120..124].try_into().unwrap()) as u64
    };
    let _ = write!(
        out,
        "port={} sector=512 count={} removable={} model=",
        port,
        n,
        info[0] & 128 != 0
    );
    text(out, 54, 94);
    let _ = write!(out, " serial=");
    if !info[20..40].iter().any(u8::is_ascii_graphic) {
        let _ = write!(out, "n/a");
    } else if full {
        text(out, 20, 40);
    } else {
        let _ = write!(out, "hidden");
    }
}
#[cfg(not(loader))]
pub fn inventory(out: &mut impl core::fmt::Write, c: pci::Device, full: bool) {
    if crate::live::mode() == 0 {
        // Never rebind the shared DMA slot of a mounted disk.
        if let Some((id, info)) = unsafe { core::ptr::addr_of!(IDENTIFIED).read() } {
            describe(out, id, &info, full);
            let _ = writeln!(out, " selected, IDENTIFY+read");
        }
        return;
    }
    let mut found = false;
    for id in ports(c) {
        match identify(c, id) {
            Ok((mut disk, info)) => {
                describe(out, id, &info, full);
                let mut sector = [0; 512];
                let marker = disk.read(VOLUME, &mut sector);
                let _ = write!(out, " unselected RO ");
                if marker.is_err() {
                    let _ = writeln!(out, "LBA128 unavailable");
                } else if let Ok(n) = crate::fs::geometry(&sector) {
                    let _ = writeln!(out, "RustFS{} sectors={n}", sector[7] as char);
                } else if &sector[..8] == b"RLIVEE01" {
                    let _ = writeln!(out, "Live image");
                } else {
                    let _ = writeln!(out, "unknown volume");
                }
                found = true;
                if disk.shutdown().is_err() {
                    let _ = writeln!(out, "AHCI stop failed");
                    return;
                }
            }
            Err(IO | "no SATA drive") => (),
            Err(e) => {
                let _ = writeln!(out, "port {id}: {e}");
                return;
            }
        }
    }
    if !found {
        let _ = writeln!(out, "no supported disk responded");
    }
}
