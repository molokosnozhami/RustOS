//! A sparse table with stable small integer keys. The first three slots
//! are inline for standard I/O. Empty extension blocks are returned even
//! when a higher-numbered descriptor is still in use.
use super::{Owned, Result};
const INLINE: usize = 3;
type Link<T, const N: usize> = Option<Owned<Chunk<T, N>>>;
struct Chunk<T, const N: usize> {
    base: usize,
    used: usize,
    slots: [Option<T>; N],
    next: Link<T, N>,
}
pub struct Slots<T, const N: usize> {
    pub inline: [Option<T>; INLINE],
    first: Link<T, N>,
    blocks: usize,
}
// May own an unlinked, empty block. Dropping this reservation on any
// failure does not alter the table or require memory for rollback.
pub struct Vacant<T, const N: usize> {
    pub id: usize,
    block: Link<T, N>,
}
impl<T, const N: usize> Slots<T, N> {
    pub fn new(inline: [Option<T>; INLINE]) -> Self {
        const {
            assert!(N > 0 && size_of::<Chunk<T, N>>() <= 4096);
        }
        Self {
            inline,
            first: None,
            blocks: 0,
        }
    }
    pub fn allocated_bytes(&self) -> usize {
        self.blocks * size_of::<Chunk<T, N>>().next_power_of_two()
    }
    pub fn iter(&self) -> impl Iterator<Item = &T> {
        let chunks = core::iter::successors(self.first.as_deref(), |c| c.next.as_deref());
        self.inline
            .iter()
            .chain(chunks.flat_map(|c| c.slots.iter()))
            .flatten()
    }
    pub fn get(&self, id: usize) -> Option<&T> {
        if id < INLINE {
            return self.inline[id].as_ref();
        }
        let mut p = self.first.as_deref();
        while let Some(c) = p {
            if id < c.base + N {
                return c.slots.get(id.checked_sub(c.base)?)?.as_ref();
            }
            p = c.next.as_deref();
        }
        None
    }
    fn link(&mut self, id: usize) -> &mut Link<T, N> {
        let mut p = &mut self.first;
        while p.as_ref().is_some_and(|c| c.base + N <= id) {
            p = &mut p.as_mut().unwrap().next;
        }
        p
    }
    pub fn at_mut(&mut self, id: usize) -> &mut T {
        if id < INLINE {
            return self.inline[id].as_mut().unwrap();
        }
        let c = self.link(id).as_mut().unwrap();
        let at = id - c.base;
        c.slots[at].as_mut().unwrap()
    }
    pub fn reserve_at(&self, id: usize) -> Result<Vacant<T, N>> {
        assert!(self.get(id).is_none());
        if id < INLINE {
            return Ok(Vacant { id, block: None });
        }
        let base = INLINE + (id - INLINE) / N * N;
        let mut p = self.first.as_deref();
        while let Some(c) = p {
            if c.base == base {
                return Ok(Vacant { id, block: None });
            }
            if c.base > base {
                break;
            }
            p = c.next.as_deref();
        }
        let block = Owned::new(Chunk {
            base,
            used: 0,
            slots: [const { None }; N],
            next: None,
        })?;
        Ok(Vacant {
            id,
            block: Some(block),
        })
    }
    pub fn reserve(&self) -> Result<Vacant<T, N>> {
        if let Some(id) = self.inline.iter().position(Option::is_none) {
            return Ok(Vacant { id, block: None });
        }
        let mut base = INLINE;
        let mut p = self.first.as_deref();
        while let Some(c) = p {
            if c.base != base {
                break;
            }
            if c.used < N {
                let id = base + c.slots.iter().position(Option::is_none).unwrap();
                return Ok(Vacant { id, block: None });
            }
            base += N;
            p = c.next.as_deref();
        }
        let block = Owned::new(Chunk {
            base,
            used: 0,
            slots: [const { None }; N],
            next: None,
        })?;
        Ok(Vacant {
            id: base,
            block: Some(block),
        })
    }
    // No intervening mutation of this table between reserve and insert.
    pub fn insert(&mut self, free: Vacant<T, N>, value: T) -> usize {
        let id = free.id;
        let slot = if id < INLINE {
            &mut self.inline[id]
        } else {
            if free.block.is_some() {
                self.blocks += 1;
            }
            let link = self.link(id);
            if let Some(mut block) = free.block {
                block.next = link.take();
                *link = Some(block);
            }
            let c = link.as_mut().unwrap();
            c.used += 1;
            let at = id - c.base;
            &mut c.slots[at]
        };
        assert!(slot.is_none());
        *slot = Some(value);
        id
    }
    pub fn remove(&mut self, id: usize) -> T {
        if id < INLINE {
            return self.inline[id].take().unwrap();
        }
        let p = self.link(id);
        let c = p.as_mut().unwrap();
        let at = id - c.base;
        let item = c.slots[at].take().unwrap();
        c.used -= 1;
        if c.used == 0 {
            *p = c.next.take();
            self.blocks -= 1;
        }
        item
    }
    pub fn retain(&mut self, mut keep: impl FnMut(&mut T) -> bool) {
        for slot in &mut self.inline {
            if slot.as_mut().is_some_and(|t| !keep(t)) {
                *slot = None;
            }
        }
        let mut p = &mut self.first;
        while let Some(c) = p.as_mut() {
            let c = &mut **c;
            for slot in &mut c.slots {
                if slot.as_mut().is_some_and(|t| !keep(t)) {
                    *slot = None;
                    c.used -= 1;
                }
            }
            if c.used == 0 {
                *p = c.next.take();
                self.blocks -= 1;
            } else {
                p = &mut p.as_mut().unwrap().next;
            }
        }
    }
}
impl<T, const N: usize> Drop for Slots<T, N> {
    fn drop(&mut self) {
        // Process exit under memory pressure must use bounded stack.
        while let Some(mut c) = self.first.take() {
            self.first = c.next.take();
        }
    }
}
