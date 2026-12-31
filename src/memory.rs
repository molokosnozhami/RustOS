mod bios;
mod checks;
mod frames;
mod heap;
mod slots;
pub use slots::Slots;
pub mod paging;
pub use checks::self_test;
use core::{
    arch::asm,
    cell::UnsafeCell,
    sync::atomic::{AtomicBool, Ordering},
};
#[cfg(feature = "memory-test")]
pub use frames::OOM;
use frames::*;
pub use frames::{Phys, PAGE};
pub use heap::{Block, Buffer, Owned, Shared};

struct State {
    pool: Pool<'static>,
    heap: heap::Heap,
    nx: usize,
    root: Phys,
    mmio: usize,
}

impl State {
    fn allocate_zero(
        &mut self,
        pages: usize,
        align: usize,
        end: usize,
        owner: u32,
    ) -> Result<Phys> {
        let p = self.pool.take(pages, align, end, owner)?;
        // Both boot and kernel mappings identity-map every managed frame.
        unsafe {
            core::ptr::write_bytes(p.0 as *mut u8, 0, pages * PAGE);
        }
        Ok(p)
    }
}

// BSP only. AP workers never allocate or enter the scheduler.
// Entry from an ISR is forbidden. Fail closed on accidental reentry.
struct Global(UnsafeCell<Option<State>>);
unsafe impl Sync for Global {}
static GLOBAL: Global = Global(UnsafeCell::new(None));
static BUSY: AtomicBool = AtomicBool::new(false);
fn locked<T>(f: impl FnOnce(&mut State) -> T) -> T {
    let flags: usize;
    unsafe {
        asm!("pushfq","pop {}","cli",out(reg)flags);
    }
    assert!(!BUSY.swap(true, Ordering::Acquire), "recursive allocation");
    let state = unsafe {
        (&mut *GLOBAL.0.get())
            .as_mut()
            .expect("memory not initialized")
    };
    let result = f(state);
    #[cfg(debug_assertions)]
    {
        state.pool.check().expect("frame accounting");
        state.check_heap().expect("heap accounting");
    }
    BUSY.store(false, Ordering::Release);
    if flags & 512 != 0 {
        unsafe { asm!("sti", options(nostack)) }
    }
    result
}

// Called once, with interrupts disabled, before any device starts DMA.
pub unsafe fn init(count: usize, abar: Option<usize>) -> Result<()> {
    let (mut map, mmio) = bios::boot_map(count, abar)?;
    map.reserve_kernel(paging::kernel_end())?;
    let info = map.info;
    let addr = info.metadata as *mut u32;
    addr.write_bytes(0, info.frames);
    let mut pool = map.build(core::slice::from_raw_parts_mut(addr, info.frames))?;
    let staging = if crate::live::mode() != 0 {
        let seed = crate::live::Seed::from_bios()?;
        // The boot area is never part of a RustFS read. Keep it as a
        // separate allocation so we can drop it after the CR3 handoff.
        let drop_len = if crate::live::mode() == 3 {
            seed.len
        } else {
            65536
        };
        pool.pin_seed(seed.start, drop_len)?;
        if drop_len < seed.len {
            pool.pin_seed(seed.start + drop_len, seed.len - drop_len)?
        }
        Some((Phys(seed.start), drop_len / PAGE))
    } else {
        None
    };
    let mut state = State {
        pool,
        heap: heap::Heap::default(),
        root: Phys(0),
        nx: 0,
        mmio: mmio.len(),
    };
    state.install(mmio)?;
    if let Some((addr, pages)) = staging {
        use core::fmt::Write;
        let before = state.pool.free;
        state.pool.release(addr, pages, KERNEL)?;
        let _ = writeln!(
            crate::Serial,
            "Live handoff: free KiB {} -> {} released={} KiB\r",
            before * 4,
            state.pool.free * 4,
            pages * 4
        );
    }
    state.pool.check()?;
    GLOBAL.0.get().write(Some(state));
    Ok(())
}

// Exclusive ownership of a contiguous, zero-filled physical allocation.
// The driver must stop the device before letting a DMA allocation drop.
pub struct Pages {
    start: Phys,
    count: usize,
    owner: u32,
}
impl Pages {
    pub fn new(count: usize) -> Result<Self> {
        Self::acquire(count, 1, END, KERNEL)
    }
    // The AP mailbox, context, GDT, TSS and stacks must remain identity
    // mapped even while running a low-address Linux ELF.
    pub fn ap_stack(count: usize) -> Result<Self> {
        let start = locked(|s| {
            let p = s.pool.take_above(count, 1, paging::LINUX_END, END, KERNEL)?;
            unsafe { core::ptr::write_bytes(p.0 as *mut u8, 0, count * PAGE); }
            Ok(p)
        })?;
        Ok(Self { start, count, owner: KERNEL })
    }
    pub fn dma(count: usize, align_pages: usize, limit_exclusive: usize) -> Result<Self> {
        Self::acquire(count, align_pages, limit_exclusive, DMA)
    }
    fn acquire(count: usize, align: usize, limit: usize, owner: u32) -> Result<Self> {
        let start = locked(|s| s.allocate_zero(count, align, limit, owner))?;
        Ok(Self {
            start,
            count,
            owner,
        })
    }
    pub fn physical(&self) -> Phys {
        self.start
    }
}
impl Drop for Pages {
    fn drop(&mut self) {
        locked(|s| {
            s.pool
                .release(self.start, self.count, self.owner)
                .expect("frame owner")
        });
    }
}

pub struct Stats {
    pub info: Info,
    pub free: usize,
    pub tables: usize,
    pub heap_pages: usize,
    pub peak: usize,
    pub heap_bytes: usize,
    pub heap_peak: usize,
    pub heap_peak_pages: usize,
    pub slack: usize,
    pub nx: bool,
    pub mmio: usize,
    pub image: usize,
}
pub fn stats() -> Stats {
    locked(|s| Stats {
        info: s.pool.info,
        free: s.pool.free,
        tables: s.pool.tables,
        heap_pages: s.pool.heap,
        peak: s.pool.peak,
        heap_bytes: s.heap.requested,
        heap_peak: s.heap.peak,
        heap_peak_pages: s.heap.peak_pages,
        slack: s.heap.slack,
        nx: s.nx != 0,
        mmio: s.mmio,
        image: paging::kernel_end() - LOW,
    })
}
// Boot painted the stack before entering Rust. Scan up to the current SP only.
pub fn stack_peak() -> usize {
    let sp: usize;
    unsafe { asm!("mov {}, rsp",out(reg)sp,options(nostack,nomem,preserves_flags)) }
    let mut p = 0x50000;
    while p + 8 <= sp
        && p < 0x80000
        && unsafe { (p as *const u64).read_volatile() } == 0xa5a5a5a5a5a5a5a5
    {
        p += 8;
    }
    0x80000 - p
}

#[cfg(feature = "memory-test")]
pub fn limit(pages: Option<usize>) {
    locked(|s| s.pool.floor = pages.map_or(0, |p| s.pool.free.saturating_sub(p)));
}

#[cfg(feature = "memory-test")]
pub fn fault_test(kind: &[u8]) -> Result<()> {
    use paging::{Access, Space, Virt, BASE};
    // This entry point exists only on the separate diagnostic disk.
    unsafe {
        match kind {
            b"zero" => asm!("mov al, [rax]",inout("rax") 0usize=>_),
            b"stack" => asm!("mov rsp, 0x50000", "push rax", "ud2", options(noreturn)),
            b"text" => asm!("mov byte ptr [rax], 0",in("rax") LOW),
            b"nx" if stats().nx => asm!("jmp rax",in("rax")0x50000usize,options(noreturn)),
            b"protect" => {
                let mut space = Space::new()?;
                space.map_zero(Virt(BASE), Access::ReadWrite)?;
                space.with_active(|s| {
                    (BASE as *mut u8).write_volatile(1);
                    s.protect(Virt(BASE), Access::Read)?;
                    (BASE as *mut u8).write_volatile(2);
                    Ok(())
                })?;
            }
            _ => return Err("unknown fault or unsupported NX"),
        }
    }
    Err("expected page fault")
}
