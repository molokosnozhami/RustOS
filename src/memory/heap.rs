//! Fallible kernel heap. Each small slab keeps its own occupancy bitmap.
//! Large objects and over-aligned allocations own whole frame runs.
use super::{frames::*, locked, State};
use core::{
    alloc::Layout,
    ops::{Deref, DerefMut},
    ptr::NonNull,
};

const CLASSES: usize = 8; // 16, 32, ... 2048
#[repr(C)]
struct Slab {
    next: usize,
    used: [u64; 4],
    live: usize,
}
#[derive(Default)]
pub(super) struct Heap {
    heads: [usize; CLASSES],
    pub requested: usize,
    pub peak: usize,
    pub peak_pages: usize,
    pub slack: usize,
}
pub struct Block {
    ptr: NonNull<u8>,
    layout: Layout,
}
fn slot(layout: Layout) -> usize {
    layout
        .size()
        .max(layout.align())
        .max(16)
        .next_power_of_two()
}
impl State {
    pub(super) fn check_heap(&self) -> Result<()> {
        let mut budget = self.pool.heap;
        let mut slack = 0;
        for (i, &head) in self.heap.heads.iter().enumerate() {
            let size = 16 << i;
            let reserved = size_of::<Slab>().div_ceil(size);
            let mut addr = head;
            while addr != 0 {
                if budget == 0 || !self.pool.heap_head(addr) {
                    return Err("invalid heap list");
                }
                budget -= 1;
                let slab = unsafe { &*(addr as *const Slab) };
                let actual = slab
                    .used
                    .iter()
                    .map(|w| w.count_ones() as usize)
                    .sum::<usize>();
                let slots = PAGE / size - reserved;
                if slab.live != actual || !(1..slots).contains(&actual) {
                    return Err("invalid slab bitmap");
                }
                slack += (slots - actual) * size;
                addr = slab.next;
            }
        }
        if slack != self.heap.slack || slack + self.heap.requested > self.pool.heap * PAGE {
            return Err("invalid heap accounting");
        }
        Ok(())
    }

    fn allocate(&mut self, layout: Layout) -> Result<Block> {
        if layout.size() == 0 {
            return Err("zero length allocation");
        }
        let size = slot(layout);
        let addr = if size > PAGE / 2 {
            let pages = layout.size().div_ceil(PAGE);
            self.allocate_zero(pages, (layout.align() / PAGE).max(1), END, HEAP)?
                .0
        } else {
            let i = size.trailing_zeros() as usize - 4;
            let reserved = size_of::<Slab>().div_ceil(size);
            if self.heap.heads[i] == 0 {
                let base = self.allocate_zero(1, 1, END, HEAP)?.0;
                self.heap.heads[i] = base;
                self.heap.slack += PAGE - reserved * size;
            }
            let base = self.heap.heads[i];
            // Only a private, zero-initialized HEAP page can enter this list.
            let slab = unsafe { &mut *(base as *mut Slab) };
            let n = (reserved..PAGE / size)
                .find(|n| slab.used[n / 64] & (1u64 << (n % 64)) == 0)
                .expect("slab full");
            slab.used[n / 64] |= 1u64 << (n % 64);
            slab.live += 1;
            if slab.live + reserved == PAGE / size {
                self.heap.heads[i] = slab.next;
            }
            self.heap.slack -= size;
            let p = base + n * size;
            unsafe {
                core::ptr::write_bytes(p as *mut u8, 0, size);
            }
            p
        };
        self.heap.requested += layout.size();
        self.heap.peak = self.heap.peak.max(self.heap.requested);
        self.heap.peak_pages = self.heap.peak_pages.max(self.pool.heap);
        Ok(Block {
            ptr: NonNull::new(addr as *mut u8).unwrap(),
            layout,
        })
    }
    fn deallocate(&mut self, b: &Block) {
        let size = slot(b.layout);
        let addr = b.ptr.as_ptr() as usize;
        let base = addr & !(PAGE - 1);
        self.heap.requested -= b.layout.size();
        if size <= PAGE / 2 {
            let i = size.trailing_zeros() as usize - 4;
            let reserved = size_of::<Slab>().div_ceil(size);
            let n = (addr - base) / size;
            let slab = unsafe { &mut *(base as *mut Slab) };
            let bit = 1u64 << (n % 64);
            assert!(slab.used[n / 64] & bit != 0);
            slab.used[n / 64] &= !bit;
            if slab.live + reserved == PAGE / size {
                slab.next = self.heap.heads[i];
                self.heap.heads[i] = base;
            }
            slab.live -= 1;
            self.heap.slack += size;
            if slab.live != 0 {
                return;
            }
            let mut link = &mut self.heap.heads[i];
            while *link != base {
                assert_ne!(*link, 0);
                link = unsafe { &mut (*(*link as *mut Slab)).next };
            }
            *link = slab.next;
            self.heap.slack -= PAGE - reserved * size;
        }
        self.pool
            .release(Phys(base), b.layout.size().div_ceil(PAGE), HEAP)
            .expect("heap ownership");
    }
}
impl Block {
    pub fn new(layout: Layout) -> Result<Self> {
        locked(|s| s.allocate(layout))
    }
    pub fn bytes(&mut self) -> &mut [u8] {
        unsafe { core::slice::from_raw_parts_mut(self.ptr.as_ptr(), self.layout.size()) }
    }
}
impl Drop for Block {
    fn drop(&mut self) {
        locked(|s| s.deallocate(self))
    }
}

// Fallible, uniquely owned storage for non-Copy kernel objects. Keep all
// pointer operations here. A failed allocation drops the argument normally.
pub struct Owned<T>(Block, core::marker::PhantomData<T>);
impl<T> Owned<T> {
    pub fn new(value: T) -> Result<Self> {
        let b = Block::new(Layout::new::<T>())?;
        unsafe {
            b.ptr.cast::<T>().as_ptr().write(value);
        }
        Ok(Self(b, core::marker::PhantomData))
    }
}
impl<T> Deref for Owned<T> {
    type Target = T;
    fn deref(&self) -> &T {
        unsafe { self.0.ptr.cast::<T>().as_ref() }
    }
}
impl<T> DerefMut for Owned<T> {
    fn deref_mut(&mut self) -> &mut T {
        unsafe { self.0.ptr.cast::<T>().as_mut() }
    }
}
impl<T> Drop for Owned<T> {
    fn drop(&mut self) {
        // Drop resources before Block takes the allocator lock.
        unsafe {
            self.0.ptr.cast::<T>().as_ptr().drop_in_place();
        }
    }
}

// Fallible single-CPU shared descriptions. Never accessed from IRQs.
struct Inner<T> {
    refs: core::cell::Cell<usize>,
    data: core::cell::RefCell<T>,
}
pub struct Shared<T>(NonNull<Inner<T>>);
impl<T> Shared<T> {
    pub fn new(value: T) -> Result<Self> {
        Self::try_new_with(|e| e, || Ok(value))
    }
    // Reserve the reference-counted wrapper before a fallible operation
    // that transfers ownership, e.g. accepting a pending connection.
    pub fn try_new_with<E>(
        error: impl FnOnce(&'static str) -> E,
        make: impl FnOnce() -> core::result::Result<T, E>,
    ) -> core::result::Result<Self, E> {
        let b = Block::new(Layout::new::<Inner<T>>()).map_err(error)?;
        let value = make()?;
        let ptr = b.ptr.cast::<Inner<T>>();
        unsafe {
            ptr.as_ptr().write(Inner {
                refs: core::cell::Cell::new(1),
                data: core::cell::RefCell::new(value),
            })
        }
        core::mem::forget(b);
        Ok(Self(ptr))
    }
}
impl<T> Deref for Shared<T> {
    type Target = core::cell::RefCell<T>;
    fn deref(&self) -> &Self::Target {
        unsafe { &self.0.as_ref().data }
    }
}
impl<T> Clone for Shared<T> {
    fn clone(&self) -> Self {
        let refs = unsafe { &self.0.as_ref().refs };
        refs.set(refs.get().checked_add(1).expect("refcount overflow"));
        Self(self.0)
    }
}
impl<T> Drop for Shared<T> {
    fn drop(&mut self) {
        let refs = unsafe { &self.0.as_ref().refs };
        refs.set(refs.get() - 1);
        if refs.get() == 0 {
            unsafe { self.0.as_ptr().drop_in_place() }
            drop(Block {
                ptr: self.0.cast(),
                layout: Layout::new::<Inner<T>>(),
            });
        }
    }
}

// Avoid creating large array temporaries on the kernel stack. T is Copy,
// so initializing the buffer cannot fail or require per-element drop glue.
pub struct Buffer<T: Copy, const N: usize>(Block, core::marker::PhantomData<T>);
impl<T: Copy, const N: usize> Buffer<T, N> {
    pub fn filled(value: T) -> Result<Self> {
        let b = Block::new(Layout::new::<[T; N]>())?;
        let p = b.ptr.as_ptr().cast::<T>();
        for i in 0..N {
            unsafe { p.add(i).write(value) };
        }
        Ok(Self(b, core::marker::PhantomData))
    }
}
impl<T: Copy, const N: usize> Deref for Buffer<T, N> {
    type Target = [T; N];
    fn deref(&self) -> &Self::Target {
        unsafe { &*self.0.ptr.cast().as_ptr() }
    }
}
impl<T: Copy, const N: usize> DerefMut for Buffer<T, N> {
    fn deref_mut(&mut self) -> &mut Self::Target {
        unsafe { &mut *self.0.ptr.cast().as_ptr() }
    }
}
