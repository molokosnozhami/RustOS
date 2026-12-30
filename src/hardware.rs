//! Report to the primary console (VGA and COM1). No mounted device is
//! rebound. Internal ATA probes in Live only use IDENTIFY and READ.
use crate::{fs::Result, idle, live, memory, net, pci, smp, storage, usb, video};
use core::{arch::x86_64::__cpuid, fmt::Write, sync::atomic::Ordering::Relaxed};

pub fn report(out: &mut impl Write, args: &[u8], version: Option<u64>) -> Result<()> {
    if !matches!(args, b"" | b"full") {
        return Err("hw [full]");
    }
    let full = args == b"full";
    let _ = writeln!(
        out,
        "RustOS hw | serial numbers {} | BIOS DL={:02x}",
        if full { "included" } else { "hidden" },
        live::bios_drive()
    );
    if live::mode() != 0 {
        let _ = writeln!(
            out,
            "kernel=BIOS EDD /boot/kernel.elf seed={} KiB BIOS_ticks={} (incl menu)",
            live::word(8) / 2,
            live::bios_ticks()
        );
        if let Some(v) = version {
            let _ = writeln!(
                out,
                "root=RAM RustFS v{v} COW={} KiB volatile; USB data=RO explicit only",
                storage::OVERLAY.load(Relaxed) / 1024
            );
        } else {
            let _ = writeln!(out, "root=none; no automount; internal disks unselected");
        }
    } else {
        let _ = writeln!(
            out,
            "kernel=ATA/AHCI /boot/kernel.elf root={version:?} writes=attached image"
        );
    }
    let id = __cpuid(0);
    let brand = [
        id.ebx.to_le_bytes(),
        id.edx.to_le_bytes(),
        id.ecx.to_le_bytes(),
    ];
    let _ = writeln!(
        out,
        "CPU {} x86_64 CPUID ok",
        core::str::from_utf8(brand.as_flattened()).unwrap_or("?")
    );
    smp::report_user(out);
    let m = memory::stats();
    let _ = writeln!(
        out,
        "RAM E820={} KiB free={} KiB peak busy={} KiB allocator active",
        m.info.usable / 1024,
        m.free * 4,
        m.peak * 4
    );
    if let Some(v) = video::mode() {
        let _ = writeln!(
            out,
            "VBE active {}x{}x{} VRAM={} KiB framebuffer mapped, visual check needed",
            v.w,
            v.h,
            v.bpp,
            v.pitch * v.h / 1024
        );
    } else {
        let _ = writeln!(
            out,
            "video={} fallback VGA text / COM1",
            if live::mode() == 1 || video::requested() {
                "VBE failed"
            } else {
                "text requested"
            }
        );
    }
    let ps = unsafe { crate::inb(0x64) } != 255;
    let _ = writeln!(
        out,
        "input PS/2 status={} bytes={} USB keyboard={} mouse={} fallback COM1",
        ps,
        idle::PS2_BYTES.load(Relaxed),
        usb::KEYBOARD.load(Relaxed),
        usb::MOUSE.load(Relaxed)
    );
    let mut internal = None;
    let mut multiple = false;
    pci::find(|d| {
        let driver = match (d.class, d.subclass, d.prog_if) {
            (1, 1, _) => "IDE legacy",
            (1, 6, 1) => "AHCI",
            (12, 3, 0) => "UHCI",
            (12, 3, 16) => "OHCI",
            (12, 3, 32) => "EHCI",
            (12, 3, 48) => "xHCI",
            (12, 3, _) => "unsupported USB controller",
            (2, 0, _) if (d.vendor_id, d.device_id) == (0x8086, 0x100e) => "E1000",
            (2, _, _) => "no network driver",
            (1, _, _) => "no block driver",
            (3, _, _) => "display (BIOS)",
            _ => return false,
        };
        let _ = writeln!(
            out,
            "PCI {:02x}:{:02x}.{} {:04x}:{:04x} class={:02x}{:02x}{:02x} {}",
            d.bus,
            d.slot,
            d.function,
            d.vendor_id,
            d.device_id,
            d.class,
            d.subclass,
            d.prog_if,
            driver
        );
        if d.class == 1 && matches!(d.subclass, 1 | 6) {
            multiple |= internal.replace(*d).is_some();
        }
        false
    });
    if multiple {
        let _ = writeln!(
            out,
            "ATA/AHCI multiple controllers: no selection or probing"
        );
    } else if let Some(c) = internal {
        storage::inventory(out, c, full)
    } else {
        let _ = writeln!(out, "ATA/AHCI absent");
    }
    usb::report(out, full);
    let s = net::status();
    let _ = writeln!(
        out,
        "E1000 active={} link={} RX={} TX={} {}",
        s[0],
        s[1],
        s[9],
        s[11],
        if s[0] == 0 {
            "offline fallback"
        } else if s[9] == 0 {
            "RX unverified"
        } else {
            "RX verified"
        }
    );
    Ok(())
}
