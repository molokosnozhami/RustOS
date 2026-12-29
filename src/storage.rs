//! One synchronous drive and one DMA slot. IRQs never touch this driver.
use crate::fs::{Blocks, Result, Sector, LBA48_SECTORS, VOLUME};
use crate::{inb, inw, outb, outw, pci};
use core::ptr::{addr_of_mut, read_volatile, write_volatile};
use core::sync::atomic::{fence, Ordering};

const IO: &str = "disk I/O failed";
const LIMIT: usize = 1_000_000;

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
    completed: Option<fn()>,
    bus: Bus,
    sectors: u64,
    extended: bool,
}

enum Bus {
    Ide,
    Ahci(usize),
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

pub fn probe(c: Option<pci::Device>) -> Result<Disk> {
    let c = c.ok_or("no storage controller")?;
    let bus = match (c.subclass, c.prog_if) {
        (1, mode) if mode & 1 == 0 => Bus::Ide,
        (6, 1) => {
            let bar = c.read32(0x24);
            if bar & 7 != 0 || bar & !15 == 0 {
                return Err("unsupported AHCI BAR");
            }
            c.enable_memory_and_bus_mastering();
            Bus::Ahci(unsafe { init_ahci((bar & !15) as usize)? })
        }
        _ => return Err("unsupported storage controller"),
    };
    let mut sector = [0; 512];
    unsafe {
        match bus {
            Bus::Ide => ata(0, Request::Identify(&mut sector), false)?,
            Bus::Ahci(port) => ahci(port, 0, Request::Identify(&mut sector))?,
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
    let mut disk = Disk {
        completed: None,
        bus,
        sectors,
        extended,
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
            Bus::Ide => "ATA/IDE - verified 512 bytes at LBA 1\n",
            Bus::Ahci(_) => "SATA/AHCI - verified 512 bytes at LBA 1\n",
        }
    }

    fn issue(&mut self, lba: u64, request: Request) -> Result<()> {
        if lba >= self.sectors {
            return Err("sector out of range");
        }
        let result = unsafe {
            match self.bus {
                Bus::Ide => ata(lba, request, self.extended),
                Bus::Ahci(port) => ahci(port, lba, request),
            }
        };
        if result.is_ok() {
            if let Some(f) = self.completed {
                f();
            }
        }
        result
    }
}

impl Blocks for Disk {
    fn capacity(&self) -> u64 {
        self.sectors
    }
    fn read(&mut self, lba: u64, data: &mut Sector) -> Result<()> {
        self.issue(lba, Request::Read(data))
    }
    fn write(&mut self, lba: u64, data: &Sector) -> Result<()> {
        // Bootloader and volume marker are immutable in the guest.
        if lba <= VOLUME {
            return Err("protected sector");
        }
        self.issue(lba, Request::Write(data))
    }
    fn flush(&mut self) -> Result<()> {
        self.issue(0, Request::Flush)
    }
}

unsafe fn ata_wait(data_ready: bool) -> Result<()> {
    for _ in 0..4 {
        inb(0x3f6);
    }
    for _ in 0..LIMIT {
        let status = inb(0x1f7);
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

unsafe fn ata(lba: u64, request: Request, extended: bool) -> Result<()> {
    // Primary master. LBA48 writes the high-order task-file registers first.
    let identify = matches!(request, Request::Identify(_));
    let head = if identify {
        0xa0
    } else if extended {
        0xe0
    } else {
        0xe0 | ((lba >> 24) as u8 & 15)
    };
    outb(0x1f6, head);
    ata_wait(false)?;
    if matches!(request, Request::Flush) {
        outb(0x1f7, if extended { 0xea } else { 0xe7 });
        return ata_wait(false);
    }
    if extended {
        outb(0x1f1, 0);
        outb(0x1f2, 0);
        outb(0x1f3, (lba >> 24) as u8);
        outb(0x1f4, (lba >> 32) as u8);
        outb(0x1f5, (lba >> 40) as u8);
    }
    outb(0x1f1, 0);
    outb(0x1f2, (!identify) as u8);
    outb(0x1f3, lba as u8);
    outb(0x1f4, (lba >> 8) as u8);
    outb(0x1f5, (lba >> 16) as u8);
    let opcode = match request {
        Request::Identify(_) => 0xec,
        Request::Write(_) if extended => 0x34,
        Request::Write(_) => 0x30,
        _ if extended => 0x24,
        _ => 0x20,
    };
    outb(0x1f7, opcode);
    ata_wait(true)?;
    match request {
        Request::Identify(buf) | Request::Read(buf) => {
            for pair in buf.as_chunks_mut::<2>().0 {
                *pair = inw(0x1f0).to_le_bytes();
            }
        }
        Request::Write(buf) => {
            for pair in buf.as_chunks::<2>().0 {
                outw(0x1f0, u16::from_le_bytes(*pair));
            }
        }
        Request::Flush => unreachable!(),
    }
    ata_wait(false)
}

unsafe fn init_ahci(base: usize) -> Result<usize> {
    let ghc = mmio_read32(base, 4);
    mmio_write32(base, 4, (ghc | (1 << 31)) & !3);
    let implemented = mmio_read32(base, 0x0c);
    for id in 0..32 {
        if implemented & (1 << id) == 0 {
            continue;
        }
        let port = base + 0x100 + id * 0x80;
        if mmio_read32(port, 0x28) & 15 != 3
            || !matches!(mmio_read32(port, 0x24), 0x101 | 0xffffffff)
        {
            continue;
        }
        if !stop_engine(port) || mmio_read32(port, 0x34) | mmio_read32(port, 0x38) != 0 {
            return Err("AHCI port busy");
        }
        mmio_write32(port, 0x14, 0);
        mmio_write32(port, 0x30, u32::MAX);
        mmio_write32(port, 0x00, addr_of_mut!(DMA.list) as u32);
        mmio_write32(port, 0x04, 0);
        mmio_write32(port, 0x08, addr_of_mut!(DMA.fis) as u32);
        mmio_write32(port, 0x0c, 0);
        start_engine(port);
        return Ok(port);
    }
    Err("no SATA drive")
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
    for _ in 0..1_000_000 {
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
