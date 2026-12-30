//! BIOS stage 2. Only installed A/B decisions write metadata.
#![no_std]
#![no_main]

use core::arch::{asm, global_asm};
use core::ops::{Deref, DerefMut};
use core::panic::PanicInfo;

#[allow(dead_code)]
#[path = "../src/ab.rs"]
mod ab;
#[path = "../src/memory/bios.rs"]
mod bios;
mod elf;
#[allow(dead_code)]
#[path = "../src/memory/frames.rs"]
mod frames;
#[allow(dead_code)]
#[path = "../src/fs.rs"]
mod fs;
#[allow(dead_code)]
#[path = "../src/machine.rs"]
mod machine;
#[path = "../src/memops.rs"]
mod memops;
#[path = "../src/pci.rs"]
mod pci;
#[allow(dead_code)]
#[path = "../src/storage.rs"]
mod storage;
use machine::*;

global_asm!(
    r#"
    .section .text.entry,"ax"
    .global _start
_start:
    jmp 2f
    .balign 8
    .ascii "RUSTLDR2"
    .code16
    jmp video_boot
    .code64
2:
    cld
    mov r12d, edi
    mov edi, offset __bss_start
    mov ecx, offset __bss_end
    sub ecx, edi
    xor eax, eax
    rep stosb
    mov edi, r12d
    call loader_main
    mov rbx, rax
    # Watermark the kernel stack after all stage 2 frames are gone.
    mov edi, 0x50000
    mov eax, 0xa5a5a5a5
    mov ecx, 0x30000/4
    rep stosd
    mov rsp, 0x7fff8
    mov edi, r12d
    jmp rbx
"#
);

global_asm!(include_str!("video.S"));
global_asm!(include_str!("live.S"));
global_asm!(include_str!("installed.S"));

#[path = "../src/live.rs"]
#[allow(dead_code)]
mod live;

// Only instantiated for the fixed 24-sector RustFS journal.
struct Buffer<T, const N: usize>([T; N]);
impl<T: Copy, const N: usize> Buffer<T, N> {
    fn filled(value: T) -> fs::Result<Self> {
        Ok(Self([value; N]))
    }
}
impl<T, const N: usize> Deref for Buffer<T, N> {
    type Target = [T; N];
    fn deref(&self) -> &Self::Target {
        &self.0
    }
}
impl<T, const N: usize> DerefMut for Buffer<T, N> {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.0
    }
}

#[no_mangle]
extern "C" fn loader_main(count: usize) -> usize {
    Serial.init();
    Serial.write_str("RustOS stage 2 | RustFS /boot/kernel.elf\r\n");
    match load(count) {
        Ok(entry) => entry,
        Err(e) => stop(e),
    }
}

fn load(count: usize) -> fs::Result<usize> {
    if live::mode() != 0 {
        Serial.write_str("Live: BIOS EDD -> RAM seed, no ATA/AHCI boot probe\r\n");
        let seed = live::Seed::from_bios()?;
        let (map, _) = unsafe { bios::boot_map(count, None)? };
        if seed.start + seed.len > map.kernel_limit()? {
            return Err("Live seed outside E820");
        }
        seed.check()?;
        let limit = seed.start;
        return load_from(map, seed, limit).map(|p| p.0);
    }
    let device = pci::find_storage_controller(&Serial);
    let (map, _) = unsafe { bios::boot_map(count, device.as_ref().and_then(storage::abar))? };
    let disk = storage::probe(device)?;
    if unsafe { (0x5e30 as *const u8).read() } != 0 {
        let mut disk = disk.view(0, disk.physical(), true)?;
        let mut r = ab::Record::load(&mut disk)?;
        if r.phase == ab::INIT {
            return Err("unfinished install: boot matching USB Live");
        }
        if r.disk != disk.identity || ab::boot_crc(&mut disk, 0)? != r.boot {
            return Err("installation identity or boot mismatch");
        }
        let choice = unsafe { (0x5e32 as *const u8).read() };
        let mut i = if choice == 3 {
            r.active
        } else {
            r.choose(&mut disk, choice == 2)?
        };
        for attempt in 0..2 {
            let start = r.start(i);
            let result = ab::verify(&mut disk, start, r.span, r.kits[i as usize]).and_then(|h| {
                let (fresh, _) =
                    unsafe { bios::boot_map(count, device.as_ref().and_then(storage::abar))? };
                load_from(fresh, ab::view(&mut disk, start, &h), usize::MAX).map(|p| p.0)
            });
            match result {
                Ok(entry) => {
                    unsafe { (0x5e31 as *mut u8).write(i) }
                    Serial.write_str(if i == 0 {
                        "Boot slot A\r\n"
                    } else {
                        "Boot slot B\r\n"
                    });
                    disk.shutdown()?;
                    return Ok(entry);
                }
                Err(e) => {
                    Serial.write_str(e);
                    Serial.write_str("\r\n");
                    if attempt != 0 || r.valid != 3 {
                        return Err("no valid slot: boot USB Live; do not format");
                    }
                    // Only persist a fallback after the other slot also verifies.
                    ab::verify(&mut disk, r.start(1 - i), r.span, r.kits[(1 - i) as usize])
                        .map_err(|_| "no valid slot: boot USB Live; do not format")?;
                    i = r.rollback(&mut disk, i)?;
                }
            }
        }
        return Err(ab::INVALID);
    }
    let (entry, disk) = load_from(map, disk, usize::MAX)?;
    disk.shutdown()?;
    Ok(entry)
}
fn load_from<D: fs::Blocks>(mut map: frames::Map, disk: D, limit: usize) -> fs::Result<(usize, D)> {
    let mut volume = fs::Volume::mount_read_only(disk)?;
    let (len, plan) =
        volume.inspect(fs::KERNEL_PATH, |n, header| Ok((n, elf::parse(n, header)?)))?;
    // This also verifies space for frame metadata after the loaded image.
    const {
        assert!(elf::BASE == frames::LOW);
    }
    map.reserve_kernel(plan.end)?;
    if plan.end > limit || map.info.metadata + map.info.meta_pages * 4096 > limit {
        return Err("Live seed overlaps ELF or allocator");
    }
    // Only the validated, contiguous RAM range above the loader is touched.
    let image =
        unsafe { core::slice::from_raw_parts_mut(elf::BASE as *mut u8, plan.end - elf::BASE) };
    image.fill(0); // BSS and page padding
    let mut pos = 0;
    volume.read(fs::KERNEL_PATH, |chunk| {
        let next = pos + chunk.len();
        for seg in &plan.segments {
            let from = pos.max(seg.offset);
            let to = next.min(seg.offset + seg.size);
            if from < to {
                let dest = seg.addr - elf::BASE + (from - seg.offset);
                image[dest..dest + (to - from)].copy_from_slice(&chunk[from - pos..to - pos]);
            }
        }
        pos = next;
        Ok(())
    })?;
    if pos != len {
        return Err("kernel length changed during load");
    }
    Ok((plan.entry, volume.into_disk()))
}

fn stop(reason: &str) -> ! {
    let mut cell = 0;
    for msg in ["RustOS stage 2: /boot/kernel.elf: ", reason] {
        Serial.write_str(msg);
        for b in msg.bytes() {
            unsafe {
                (0xb8000 as *mut u16)
                    .add(cell)
                    .write_volatile(0x4f00 | b as u16);
            }
            cell += 1;
        }
    }
    Serial.write_str("\r\n");
    loop {
        unsafe {
            asm!("cli; hlt");
        }
    }
}

#[panic_handler]
fn panic(_: &PanicInfo) -> ! {
    stop("loader panic")
}
