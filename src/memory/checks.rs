use super::{
    frames::*,
    locked,
    paging::{Access, Space, Virt, BASE},
    stats, Block, Pages,
};
use core::alloc::Layout;

fn require(ok: bool) -> Result<()> {
    if ok {
        Ok(())
    } else {
        Err("memory self-check failed")
    }
}

fn verify(mut pair: (Block, u8)) -> Result<()> {
    require(pair.0.bytes().iter().all(|&b| b == pair.1))
}

fn patterns() -> Result<()> {
    let mut slots: [Option<(Block, u8)>; 32] = [const { None }; 32];
    let mut seed = 0x4129a361u32;
    for step in 0..4096 {
        seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
        let i = (seed >> 27) as usize;
        if let Some(old) = slots[i].take() {
            verify(old)?;
        }
        let size = 1 + ((seed as usize >> 8) & ((1 << (seed % 14)) - 1));
        let align = 1 << ((seed >> 19) % 15);
        let mut b = Block::new(Layout::from_size_align(size, align).unwrap())?;
        let bytes = b.bytes();
        require((bytes.as_ptr() as usize).is_multiple_of(align) && bytes.iter().all(|&v| v == 0))?;
        let sample = (seed as u8) | 1;
        bytes.fill(sample);
        slots[i] = Some((b, sample));
        if step % 127 == 0 {
            locked(|s| s.check_heap())?;
        }
    }
    for old in slots.into_iter().flatten() {
        verify(old)?;
    }
    Ok(())
}

fn mappings() -> Result<()> {
    let va = Virt(BASE + 0x2000);
    let p = va.0 as *mut u64;
    for n in 1..=4u64 {
        let mut a = Space::new()?;
        let mut b = Space::new()?;
        let top = a.map_stack(3)?;
        require(a.map_zero(top, Access::ReadWrite).is_err())?;
        require(
            a.map_zero(Virt(top.0 - 4 * PAGE), Access::ReadWrite)
                .is_err(),
        )?;
        require(a.map_zero(Virt(0), Access::Read).is_err())?;
        a.map_zero(va, Access::ReadWrite)?;
        require(a.map_zero(va, Access::ReadWrite).is_err())?;
        b.map_zero(va, Access::ReadWrite)?;
        a.with_active(|_| unsafe { p.write_volatile(n) });
        b.with_active(|_| unsafe {
            require(p.read_volatile() == 0)?;
            p.write_volatile(!n);
            Ok(())
        })?;
        a.with_active(|s| unsafe {
            s.protect(va, Access::Read)?;
            require(p.read_volatile() == n)?;
            s.protect(va, Access::Execute)?;
            s.unmap(va)?;
            s.map_zero(va, Access::ReadWrite)?;
            require(p.read_volatile() == 0)?;
            s.unmap(va)
        })?;
        b.with_active(|_| unsafe { require(p.read_volatile() == !n) })?;
        // Drop b with mapped pages; verify cleanup in self_test.
    }
    Ok(())
}

// All copies run under the supervisor CR3. These checks cover isolation,
// final permissions and rollback, not execution of an ELF in Ring 3.
fn low_window() -> Result<()> {
    use super::paging::{kernel_end, LINUX_START, LINUX_END};
    if kernel_end() > LINUX_START { return Ok(()); }
    let before = stats();
    for cap in 0..=4 {
        let old = locked(|s| {
            let old = s.pool.floor;
            s.pool.floor = old.max(s.pool.free.saturating_sub(cap));
            old
        });
        let result = Space::new_linux().and_then(|mut s| {
            s.map_zero(Virt(LINUX_START), Access::ReadWrite)
        });
        locked(|s| s.pool.floor = old);
        require(result == Err(OOM) && stats().free == before.free && stats().tables == before.tables)?;
    }
    let mut a = Space::new_linux()?;
    let mut b = Space::new_linux()?;
    let va = Virt(LINUX_START);
    require(Space::new()?.map_zero(va, Access::ReadWrite).is_err())?;
    require(a.map_zero(Virt(LINUX_START - PAGE), Access::ReadWrite).is_err())?;
    require(a.map_zero(Virt(LINUX_END), Access::ReadWrite).is_err())?;
    require(a.check_user(LOW, 1, false).is_err())?;
    a.map_zero(va, Access::ReadWrite)?;
    b.map_zero(va, Access::ReadWrite)?;
    require(a.private_pages() == 5 && b.private_pages() == 5)?;
    a.copy_out(va.0, &[7])?;
    a.protect(va, Access::Execute)?;
    require(a.copy_out(va.0, &[0]).is_err())?;
    let mut byte = [0];
    a.copy_in(va.0, &mut byte)?;
    require(byte == [7])?;
    b.copy_in(va.0, &mut byte)?;
    require(byte == [0])?;
    a.unmap(va)?;
    require(a.private_pages() == 3 && a.check_user(va.0, 1, false).is_err())
}

fn rollback() -> Result<()> {
    let mut space = Space::new()?;
    let before = stats();
    // Two tables fit, then a third allocation must fail. No other user
    // of the allocator can run during this synchronous UP test.
    let old = locked(|s| {
        let old = s.pool.floor;
        s.pool.floor = old.max(s.pool.free.saturating_sub(2));
        old
    });
    let result = space.map_zero(Virt(BASE), Access::ReadWrite);
    let heap = Block::new(Layout::from_size_align(3 * PAGE, PAGE).unwrap());
    locked(|s| s.pool.floor = old);
    require(result == Err(OOM) && matches!(heap, Err(OOM)) && stats().free == before.free)
}

fn run() -> Result<()> {
    let dma = Pages::dma(3, 8, 16 * 1024 * 1024)?;
    let phys = dma.physical();
    require(phys.0.is_multiple_of(8 * PAGE) && phys.0 + 3 * PAGE <= 16 * 1024 * 1024)?;
    require(locked(|s| {
        s.pool.release(phys, 3, KERNEL).is_err() && s.pool.release(phys, 2, DMA).is_err()
    }))?;
    drop(dma);
    require(locked(|s| s.pool.release(phys, 3, DMA).is_err()))?;
    let one = Pages::new(1)?;
    unsafe {
        (one.physical().0 as *mut usize).write_volatile(usize::MAX);
    }
    drop(one);
    let fresh = Pages::new(1)?;
    require(unsafe { (fresh.physical().0 as *const usize).read_volatile() == 0 })?;
    drop(fresh);
    patterns()?;
    mappings()?;
    low_window()?;
    rollback()
}

#[inline(never)]
pub fn self_test() -> Result<()> {
    let a = stats();
    let result = run();
    let b = stats();
    locked(|s| s.pool.check())?;
    locked(|s| s.check_heap())?;
    require(
        (a.free, a.tables, a.heap_pages, a.heap_bytes, a.slack)
            == (b.free, b.tables, b.heap_pages, b.heap_bytes, b.slack),
    )?;
    result
}
