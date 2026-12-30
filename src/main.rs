#![no_std]
#![no_main]

use core::arch::asm;
use core::panic::PanicInfo;

#[allow(dead_code)]
mod ab;
mod editor;
mod fs;
mod hardware;
mod idle;
mod install;
#[allow(dead_code)]
#[path = "../boot/elf.rs"]
mod kernel_elf;
mod live;
mod machine;
mod memops;
mod memory;
mod net;
mod pci;
mod smp;
mod storage;
mod tasks;
mod terminal;
mod usb;

use machine::*;
use memory::Buffer;

mod vga;
mod video;
use vga::VgaText;

#[unsafe(no_mangle)]
#[link_section = ".text.entry"]
pub extern "C" fn kmain(map_entries: usize) -> ! {
    let serial = Serial;
    serial.init();
    serial.write_str("RustOS x86_64 | BIOS\r\n");

    let mut vga = VgaText::new();
    let device = pci::find_storage_controller(&serial);
    idle::init();
    let cpus = unsafe { smp::discover() };
    if let Err(e) = unsafe { memory::init(map_entries, device.as_ref().and_then(storage::abar)) } {
        serial.write_str("Memory initialization failed: ");
        serial.write_str(e);
        serial.write_str("\r\n");
        vga.write_str(e);
        loop {
            unsafe {
                asm!("cli; hlt");
            }
        }
    }
    video::init();
    vga.clear();
    vga.write_str("rust-os x86_64\nBIOS boot successful\nserial console online\n");
    #[cfg(feature = "boot-growth")]
    check_large_image();
    idle::enable();
    smp::start(cpus);
    if live::mode() != 0 {
        usb::init()
    }
    net::init();
    let disk = if live::mode() == 3 {
        Err("Live diagnostics: no automount")
    } else if live::mode() != 0 {
        storage::ram()
    } else {
        storage::probe(device).and_then(install::mount)
    }
    .map(|mut disk| {
        disk.on_complete(tasks::disk_checkpoint);
        disk
    });
    terminal::run(&mut vga, &serial, disk);
}

// Only linked into the disposable growth test. Probe the actual mappings
// after CR3 and the frame allocator have both been initialized.
#[cfg(feature = "boot-growth")]
fn check_large_image() {
    const N: usize = 2 * 1024 * 1024;
    static DATA: [u8; N] = [0x5a; N];
    static mut ZERO: [u8; N] = [0; N];
    for i in (0..N).step_by(4096).chain([N - 1]) {
        unsafe {
            assert_eq!(DATA.as_ptr().add(i).read_volatile(), 0x5a);
            let p = core::ptr::addr_of_mut!(ZERO).cast::<u8>().add(i);
            assert_eq!(p.read_volatile(), 0);
            p.write_volatile(0xa5);
        }
    }
    Serial.write_str("PASS large ELF and zeroed BSS\r\n");
}

#[panic_handler]
fn panic(info: &PanicInfo) -> ! {
    unsafe {
        asm!("cli");
    }
    let serial = Serial;
    serial.write_str("rust-os: kernel panic ");
    if let Some(loc) = info.location() {
        serial.write_str(loc.file());
        serial.write_str(" line=0x");
        for b in loc.line().to_be_bytes() {
            serial.write_hex_byte(b);
        }
    }
    serial.write_str("\r\n");
    loop {
        unsafe {
            asm!("cli; hlt", options(nomem, nostack));
        }
    }
}
