//! x86-64 four-level paging. Native slot 0 is shared supervisor memory.
//! A Linux root replaces one 2 MiB PDE of the identity map with a
//! private user PT. Sibling branches stay supervisor-only.
//! Slot 1 is private; all intermediate user entries allow RW and execution,
//! while the leaf grants exactly the requested access.
use super::{frames::*, locked, State};
use core::arch::asm;
use core::ptr::{read_volatile, write_volatile};

const PRESENT: usize = 1;
const WRITE: usize = 2;
const USER: usize = 4;
const DEVICE: usize = 24;
const HUGE: usize = 128;
const NX: usize = 1 << 63;
const MASK: usize = 0x000f_ffff_ffff_f000;
const INVALID: &str = "invalid virtual mapping";
pub const BASE: usize = 1 << 39;
pub const LINUX_START: usize = 0x400000;
pub const LINUX_END: usize = LINUX_START + 512 * PAGE;

#[derive(Clone, Copy)]
pub struct Virt(pub usize);
#[derive(Clone, Copy)]
pub enum Access {
    Read,
    ReadWrite,
    Execute,
}
pub struct Space {
    root: Phys,
    linux: bool,
    stack_guards: Option<(usize, usize)>,
}

unsafe extern "C" {
    static __text: u8;
    static __rodata: u8;
    static __data: u8;
    static __end: u8;
}

pub fn kernel_end() -> usize {
    core::ptr::addr_of!(__end) as usize
}

// Contiguous supervisor addresses, independent physical frames. All roots
// share the slot-0 PDPT. The low 4 GiB remain the identity map; these pages
// are neither DMA addresses nor accessible through a user translation.
pub struct KernelRegion {
    start: usize,
    pages: usize,
}
impl KernelRegion {
    pub fn new(start: usize, pages: usize) -> Result<Self> {
        let mut region = Self { start, pages: 0 };
        region.grow(pages)?;
        Ok(region)
    }
    pub fn addr(&self) -> usize {
        self.start
    }
    pub fn len(&self) -> usize {
        self.pages * PAGE
    }

    fn path(s: &State, va: Virt) -> [Phys; 4] {
        let mut path = [Phys(0); 4];
        path[3] = s.root;
        // The shared PDPT is installed once at boot. Only PD and PT pages
        // can be added/removed in this address range.
        for l in (1..=3).rev() {
            let raw = read(path[l], index(va.0, l));
            if raw & PRESENT == 0 {
                break;
            }
            assert_eq!(raw & (USER | HUGE | WRITE), WRITE);
            path[l - 1] = frame(raw);
        }
        path
    }
    pub fn grow(&mut self, pages: usize) -> Result<()> {
        if !(END..BASE).contains(&self.start)
            || !self.start.is_multiple_of(PAGE)
            || pages > (BASE - self.start) / PAGE
        {
            return Err(INVALID);
        }
        let original = self.pages;
        while self.pages < pages {
            let va = Virt(self.start + self.len());
            let result = locked(|s| {
                let mut path = Self::path(s, va);
                let slot = index(va.0, 0);
                if path[0].0 != 0 && read(path[0], slot) & PRESENT != 0 {
                    return Err(INVALID);
                }
                let r = (|| {
                    for l in (1..=2).rev() {
                        path[l - 1] = s.child(path[l], index(va.0, l), WRITE)?;
                    }
                    let data = s.allocate_zero(1, 1, END, KERNEL)?;
                    set(path[0], slot, data.0 | PRESENT | WRITE | s.nx);
                    invalidate(va);
                    Ok(())
                })();
                if r.is_err() {
                    Space::prune(s, path, va);
                }
                r
            });
            if let Err(e) = result {
                self.truncate(original);
                return Err(e);
            }
            self.pages += 1;
        }
        Ok(())
    }
    pub fn truncate(&mut self, pages: usize) {
        while self.pages > pages {
            self.pages -= 1;
            let va = Virt(self.start + self.len());
            locked(|s| {
                let path = Self::path(s, va);
                let slot = index(va.0, 0);
                let addr = frame(read(path[0], slot));
                set(path[0], slot, 0);
                invalidate(va);
                s.pool
                    .release(addr, 1, KERNEL)
                    .expect("kernel region owner");
                Space::prune(s, path, va);
            })
        }
    }
}
impl Drop for KernelRegion {
    fn drop(&mut self) {
        self.truncate(0);
    }
}

// Map a validated 128 KiB PCI BAR once, before creating any user roots.
// Never change an existing mapping or alias allocator-owned RAM as MMIO.
pub fn map_nic(base: usize) -> Result<()> {
    map_device(base, 1 << 17)
}
pub fn map_device(base: usize, size: usize) -> Result<()> {
    let size = size.next_multiple_of(PAGE);
    if !base.is_multiple_of(PAGE) || !(LOW..=END - size).contains(&base) {
        return Err(INVALID);
    }
    locked(|s| {
        if (base / PAGE..(base + size) / PAGE).any(|p| s.pool.ram(p)) {
            return Err(INVALID);
        }
        let pdpt = s.child(s.root, 0, WRITE)?;
        let pages = (base..base + size).step_by(PAGE);
        for a in pages.clone() {
            let pd = s.child(pdpt, index(a, 2), WRITE)?;
            let pt = s.child(pd, index(a, 1), WRITE)?;
            if read(pt, index(a, 0)) & PRESENT != 0 {
                return Err(INVALID);
            }
        }
        for a in pages {
            let pd = frame(read(pdpt, index(a, 2)));
            let pt = frame(read(pd, index(a, 1)));
            set(pt, index(a, 0), a | PRESENT | DEVICE | WRITE | s.nx);
            invalidate(Virt(a));
        }
        s.mmio += size;
        Ok(())
    })
}
fn entry(table: Phys, i: usize) -> *mut usize {
    debug_assert!(i < 512);
    (table.0 + i * 8) as *mut usize
}
fn read(table: Phys, i: usize) -> usize {
    unsafe { read_volatile(entry(table, i)) }
}
fn set(table: Phys, i: usize, v: usize) {
    unsafe { write_volatile(entry(table, i), v) }
}
fn frame(raw: usize) -> Phys {
    Phys(raw & MASK)
}
fn index(va: usize, level: usize) -> usize {
    (va >> (12 + level * 9)) & 511
}
fn empty(t: Phys) -> bool {
    (0..512).all(|i| read(t, i) & PRESENT == 0)
}
fn invalidate(va: Virt) {
    // No PCID or global mappings. Inactive roots are flushed on the next CR3 load.
    unsafe { asm!("invlpg [{}]",in(reg)va.0,options(nostack,preserves_flags)) }
}
fn load(root: Phys) {
    unsafe { asm!("mov cr3, {}",in(reg)root.0,options(nostack,preserves_flags)) }
}
fn active() -> Phys {
    let value: usize;
    unsafe { asm!("mov {}, cr3",out(reg)value,options(nostack,preserves_flags)) };
    frame(value)
}

impl State {
    fn table(&mut self) -> Result<Phys> {
        self.allocate_zero(1, 1, END, TABLE)
    }
    fn drop_table(&mut self, table: Phys) {
        self.pool
            .release(table, 1, TABLE)
            .expect("page table owner")
    }
    fn child(&mut self, parent: Phys, i: usize, flags: usize) -> Result<Phys> {
        let old = read(parent, i);
        if old & PRESENT != 0 {
            if old & HUGE != 0 || old & (USER | WRITE) != flags & (USER | WRITE) || old & NX != 0 {
                return Err(INVALID);
            }
            return Ok(frame(old));
        }
        let page = self.table()?;
        set(parent, i, page.0 | PRESENT | flags);
        Ok(page)
    }
    fn flags(&self, access: Access) -> usize {
        match access {
            Access::Execute => 0,
            Access::Read => self.nx,
            Access::ReadWrite => self.nx | WRITE,
        }
    }
    // Only the bootstrap, VGA, the detected AHCI BAR and E820 RAM are mapped.
    fn identity(&self, addr: usize, device: core::ops::Range<usize>) -> Option<usize> {
        if addr == 0 || matches!(addr, 0x4f000 | 0x80000 | 0x81000 | 0x8e000) {
            return None;
        }
        if addr == 0xb8000 || device.contains(&addr) {
            return Some(DEVICE | WRITE | self.nx);
        }
        if addr >= LOW && self.pool.ram(addr / PAGE) {
            return Some(WRITE | self.nx);
        }
        if (core::ptr::addr_of!(__text) as usize..kernel_end()).contains(&addr) {
            return Some(if addr < core::ptr::addr_of!(__rodata) as usize {
                0
            } else if addr < core::ptr::addr_of!(__data) as usize {
                self.nx
            } else {
                self.nx | WRITE
            });
        }
        match addr {
            0x9000 => Some(0), // AP startup trampoline, read-only after bootstrap
            0xa000 => Some(self.nx | WRITE),
            // The disk driver compares LBA 1 with the BIOS copy of stage 2.
            0x4000 | 0x5000 | 0x6000 | 0x7000 | 0x10000 => Some(self.nx),
            // TSS.RSP0 and IST2 reuse low memory after the loader exits.
            0x30000..=0x33fff | 0x35000..=0x38fff | 0x50000..=0x7ffff | 0x82000..=0x8dfff => {
                Some(self.nx | WRITE)
            }
            _ => None,
        }
    }

    pub(super) fn install(&mut self, device: core::ops::Range<usize>) -> Result<()> {
        // CPUID is mandatory in long mode.
        unsafe {
            use core::arch::x86_64::__cpuid;
            if __cpuid(0x80000000).eax >= 0x80000001 && (__cpuid(0x80000001).edx & (1 << 20)) != 0 {
                asm!("rdmsr","or eax, 0x800","wrmsr",in("ecx")0xc0000080u32,out("eax") _,out("edx") _,options(nostack));
                self.nx = NX;
            }
        }
        let root = self.table()?;
        let pdpt = self.child(root, 0, WRITE)?;
        for addr in
            (0..self.pool.info.frames.max(device.end.div_ceil(PAGE)) * PAGE).step_by(512 * PAGE)
        {
            let frame0 = addr / PAGE;
            if addr >= LOW && (frame0..frame0 + 512).all(|i| self.pool.ram(i)) {
                let pd = self.child(pdpt, index(addr, 2), WRITE)?;
                set(pd, index(addr, 1), addr | PRESENT | HUGE | WRITE | self.nx);
                continue;
            }
            let mut pt = None;
            for i in 0..512 {
                let p = addr + i * PAGE;
                if let Some(flags) = self.identity(p, device.clone()) {
                    let t = match pt {
                        Some(t) => t,
                        None => {
                            let pd = self.child(pdpt, index(p, 2), WRITE)?;
                            let t = self.child(pd, index(p, 1), WRITE)?;
                            pt = Some(t);
                            t
                        }
                    };
                    set(t, i, p | flags | PRESENT);
                }
            }
        }
        self.root = root;
        load(root);
        unsafe {
            asm!("mov rax, cr0","or rax, 0x10000","mov cr0, rax",out("rax") _,options(nostack))
        }
        Ok(())
    }
}

impl Space {
    pub fn new() -> Result<Self> {
        locked(|s| {
            let root = s.table()?;
            set(root, 0, read(s.root, 0));
            Ok(Self {
                root,
                linux: false,
                stack_guards: None,
            })
        })
    }
    pub fn linux(&self) -> bool { self.linux }

    pub fn new_linux() -> Result<Self> {
        // A diagnostic kernel may deliberately grow past 4 MiB. Never
        // overlay code, static data, the IDT or kernel continuations.
        if kernel_end() > LINUX_START {
            return Err("ELF: Linux window overlaps kernel image");
        }
        let mut space = Self::new()?;
        space.linux = true;
        locked(|s| -> Result<()> {
            let kpdpt = frame(read(s.root, 0));
            let kpd = frame(read(kpdpt, 0));
            set(space.root, 0, 0);
            let pdpt = s.child(space.root, 0, USER | WRITE)?;
            let pd = s.child(pdpt, 0, USER | WRITE)?;
            // Only the static 4 GiB supervisor map. Never clone the
            // dynamically changing kernel regions above it.
            for i in 1..4 {
                set(pdpt, i, read(kpdpt, i) & !USER);
            }
            for i in 0..512 {
                if i != index(LINUX_START, 1) {
                    set(pd, i, read(kpd, i) & !USER);
                }
            }
            Ok(())
        })?;
        Ok(space)
    }

    fn user_range(&self, addr: usize, end: usize) -> bool {
        (addr >= BASE && end <= 2 * BASE)
            || (self.linux && addr >= LINUX_START && end <= LINUX_END)
    }

    // User pages are private, never MMIO or shared kernel mappings. Walk
    // the inactive tree, then use the supervisor identity map. No user
    // address is ever dereferenced, even if a process supplies a bad RSP.
    fn translation(&self, addr: usize, write: bool) -> Result<usize> {
        let page = addr & !(PAGE - 1);
        let t = self.path(Virt(page))?[0];
        if t.0 == 0 {
            return Err(INVALID);
        }
        let e = read(t, index(page, 0));
        let required = PRESENT | USER | if write { WRITE } else { 0 };
        if e & required != required {
            return Err(INVALID);
        }
        Ok(frame(e).0 + (addr - page))
    }
    pub fn check_user(&self, addr: usize, n: usize, write: bool) -> Result<()> {
        if n == 0 {
            return Ok(());
        }
        let end = addr.checked_add(n).ok_or(INVALID)?;
        if !self.user_range(addr, end) {
            return Err(INVALID);
        }
        for page in ((addr & !(PAGE - 1))..end).step_by(PAGE) {
            self.translation(page, write)?;
        }
        Ok(())
    }
    pub fn copy_in(&self, mut addr: usize, mut dst: &mut [u8]) -> Result<()> {
        self.check_user(addr, dst.len(), false)?;
        while !dst.is_empty() {
            let n = dst.len().min(PAGE - addr % PAGE);
            let src = self.translation(addr, false)?;
            unsafe { core::ptr::copy_nonoverlapping(src as *const u8, dst.as_mut_ptr(), n) }
            dst = &mut dst[n..];
            addr += n;
        }
        Ok(())
    }
    pub fn copy_out(&mut self, mut addr: usize, mut src: &[u8]) -> Result<()> {
        self.check_user(addr, src.len(), true)?;
        while !src.is_empty() {
            let n = src.len().min(PAGE - addr % PAGE);
            let dst = self.translation(addr, true)?;
            unsafe { core::ptr::copy_nonoverlapping(src.as_ptr(), dst as *mut u8, n) }
            src = &src[n..];
            addr += n;
        }
        Ok(())
    }
    // Private PML4, private tables and leaf pages. The shared supervisor
    // branch is deliberately excluded. Only used at process creation.
    pub fn private_pages(&self) -> usize {
        fn count(t: Phys, level: usize) -> usize {
            let mut n = 1;
            for i in 0..512 {
                let e = read(t, i);
                if e & (PRESENT | USER) == (PRESENT | USER) {
                    n += if level == 0 {
                        1
                    } else {
                        count(frame(e), level - 1)
                    };
                }
            }
            n
        }
        count(self.root, 3)
    }
    fn owner(&self) -> u32 {
        (self.root.0 / PAGE) as u32
    }
    fn path(&self, va: Virt) -> Result<[Phys; 4]> {
        if !va.0.is_multiple_of(PAGE) || !self.user_range(va.0, va.0.saturating_add(PAGE)) {
            return Err(INVALID);
        }
        let mut path = [Phys(0); 4];
        path[3] = self.root;
        for l in (1..=3).rev() {
            let e = read(path[l], index(va.0, l));
            if e & PRESENT == 0 {
                break;
            }
            if e & (USER | WRITE | HUGE | NX) != (USER | WRITE) {
                return Err(INVALID);
            }
            path[l - 1] = frame(e);
        }
        Ok(path)
    }
    fn prune(s: &mut State, path: [Phys; 4], va: Virt) {
        for level in 0..3 {
            let page = path[level];
            if page.0 == 0 {
                continue;
            }
            if !empty(page) {
                break;
            }
            set(path[level + 1], index(va.0, level + 1), 0);
            invalidate(va);
            s.drop_table(page);
        }
    }
    pub fn map_zero(&mut self, va: Virt, access: Access) -> Result<()> {
        if self
            .stack_guards
            .is_some_and(|(lo, hi)| va.0 == lo || va.0 == hi)
        {
            return Err("stack guard");
        }
        locked(|s| {
            let mut path = self.path(va)?;
            let slot = index(va.0, 0);
            if path[0].0 != 0 && read(path[0], slot) & PRESENT != 0 {
                return Err("page already mapped");
            }
            let result = (|| {
                for l in (1..=3).rev() {
                    path[l - 1] = s.child(path[l], index(va.0, l), USER | WRITE)?;
                }
                let data = s.allocate_zero(1, 1, END, self.owner())?;
                set(path[0], slot, data.0 | PRESENT | USER | s.flags(access));
                invalidate(va);
                Ok(())
            })();
            if result.is_err() {
                Self::prune(s, path, va);
            }
            result
        })
    }
    // One downward-growing private stack per address space. The returned
    // top points just past the last writable byte. Guard pages stay unmapped.
    pub fn map_stack(&mut self, pages: usize) -> Result<Virt> {
        let top = 2 * BASE - PAGE;
        if pages == 0 || pages > BASE / PAGE - 2 || self.stack_guards.is_some() {
            return Err(INVALID);
        }
        let bottom = top - pages * PAGE;
        for guard in [bottom - PAGE, top] {
            let t = self.path(Virt(guard))?[0];
            if t.0 != 0 && read(t, index(guard, 0)) & PRESENT != 0 {
                return Err(INVALID);
            }
        }
        for addr in (bottom..top).step_by(PAGE) {
            if let Err(e) = self.map_zero(Virt(addr), Access::ReadWrite) {
                for p in (bottom..addr).step_by(PAGE) {
                    self.unmap(Virt(p))?;
                }
                return Err(e);
            }
        }
        self.stack_guards = Some((bottom - PAGE, top));
        Ok(Virt(top))
    }

    pub fn protect(&mut self, va: Virt, access: Access) -> Result<()> {
        locked(|s| {
            let table = self.path(va)?[0];
            let i = index(va.0, 0);
            if table.0 == 0 || read(table, i) & PRESENT == 0 {
                return Err(INVALID);
            }
            let addr = frame(read(table, i));
            set(table, i, addr.0 | PRESENT | USER | s.flags(access));
            invalidate(va);
            Ok(())
        })
    }
    pub fn unmap(&mut self, va: Virt) -> Result<()> {
        locked(|s| {
            let path = self.path(va)?;
            let i = index(va.0, 0);
            if path[0].0 == 0 || read(path[0], i) & PRESENT == 0 {
                return Err(INVALID);
            }
            let addr = frame(read(path[0], i));
            set(path[0], i, 0);
            invalidate(va);
            s.pool.release(addr, 1, self.owner())?;
            Self::prune(s, path, va);
            Ok(())
        })
    }
    fn destroy(&self, s: &mut State, t: Phys, level: usize) {
        for i in 0..512 {
            let e = read(t, i);
            if e & (PRESENT | USER) != (PRESENT | USER) {
                continue;
            }
            if level == 0 {
                s.pool
                    .release(frame(e), 1, self.owner())
                    .expect("mapping owner");
            } else {
                self.destroy(s, frame(e), level - 1);
            }
        }
        s.drop_table(t);
    }
    pub(crate) fn root(&self) -> Phys {
        self.root
    }
    // Kernel stack, code and metadata are shared supervisor pages in slot 0.
    // A closure cannot return an address-space guard or leave CR3 switched.
    pub fn with_active<R>(&mut self, body: impl FnOnce(&mut Self) -> R) -> R {
        let old = active();
        load(self.root);
        let result = body(self);
        load(old);
        result
    }
}
impl Drop for Space {
    fn drop(&mut self) {
        locked(|s| {
            assert_ne!(self.root, active());
            self.destroy(s, self.root, 3);
        });
    }
}

// The scheduler's own storage, frame allocator metadata and data pages
// may have physical addresses in the overlaid window. Use only a BSP
// stack copy of Context under the guest CR3. Interrupts stay disabled
// until enter_user's IRETQ; the trap returns with IF=0.
#[inline(never)]
pub unsafe fn enter_linux(root: Phys, context: crate::idle::Context) -> (crate::idle::Context, u64) {
    let mut local = context;
    let old = active();
    asm!("cli", options(nostack));
    load(root);
    let addr = crate::idle::enter_user(&mut local);
    load(old);
    (local, addr)
}
