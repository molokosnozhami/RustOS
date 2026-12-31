//! The hash buckets hold heads, not slots. Chains can grow one allocation
//! at a time even with fragmented physical RAM. PID 0 is never issued.
use super::{Exit, Process, State};
use crate::{fs::Result, memory::Owned};
use core::ops::{Index, IndexMut};

const BUCKETS: usize = 256;
struct Node {
    process: Process,
    next: Option<Owned<Node>>,
}
const _: () = assert!(size_of::<Node>() <= 1024);

#[derive(Default, Copy, Clone)]
pub(super) struct Links {
    prev: u32,
    pub next: u32,
}
pub(super) struct Table {
    buckets: [Option<Owned<Node>>; BUCKETS],
    pub first: u32,
    last: u32,
    // The single shell can yield while streaming a long process listing.
    pub listing: u32,
    pub len: usize,
}
impl Table {
    pub const fn new() -> Self {
        Self {
            buckets: [const { None }; BUCKETS],
            first: 0,
            last: 0,
            listing: 0,
            len: 0,
        }
    }
    pub fn get(&self, pid: u32) -> Option<&Process> {
        let mut p = self.buckets[pid as usize % BUCKETS].as_deref();
        while let Some(node) = p {
            if node.process.pid == pid {
                return Some(&node.process);
            }
            p = node.next.as_deref();
        }
        None
    }
    fn link(&mut self, pid: u32) -> &mut Option<Owned<Node>> {
        let mut slot = &mut self.buckets[pid as usize % BUCKETS];
        while slot.as_ref().is_some_and(|p| p.process.pid != pid) {
            slot = &mut slot.as_mut().unwrap().next;
        }
        slot
    }
    pub fn insert(&mut self, process: Process) -> Result<()> {
        let pid = process.pid;
        // Never detach an existing chain until the new node is allocated.
        let mut node = Owned::new(Node {
            process,
            next: None,
        })?;
        node.process.order.prev = self.last;
        if self.last != 0 {
            let last = self.last;
            self[last].order.next = pid
        } else {
            self.first = pid
        }
        self.last = pid;
        let head = &mut self.buckets[pid as usize % BUCKETS];
        node.next = head.take();
        *head = Some(node);
        self.len += 1;
        Ok(())
    }
    pub fn remove(&mut self, pid: u32) {
        let slot = self.link(pid);
        let mut node = slot.take().expect("missing process");
        *slot = node.next.take();
        assert!(node.process.task.links.is_none());
        let Links { prev, next } = node.process.order;
        if self.listing == pid {
            self.listing = next;
        }
        if prev == 0 {
            self.first = next
        } else {
            self[prev].order.next = next
        }
        if next == 0 {
            self.last = prev
        } else {
            self[next].order.prev = prev
        }
        self.len -= 1;
        // Only this node and its resources are dropped.
    }
    pub fn visit_mut(&mut self, mut f: impl FnMut(&mut Process)) {
        for head in &mut self.buckets {
            let mut item = head.as_deref_mut();
            while let Some(node) = item {
                f(&mut node.process);
                item = node.next.as_deref_mut();
            }
        }
    }
}
impl Index<u32> for Table {
    type Output = Process;
    fn index(&self, pid: u32) -> &Process {
        self.get(pid).expect("unknown process link")
    }
}
impl IndexMut<u32> for Table {
    fn index_mut(&mut self, pid: u32) -> &mut Process {
        &mut self
            .link(pid)
            .as_mut()
            .expect("unknown process link")
            .process
    }
}

// Each ELF child reserves one receipt before becoming visible. Move it
// here at exit, so even a burst of exits under OOM needs no allocation.
// As with Table, bucket count affects lookup time, never capacity.
type Link = Option<Owned<Receipt>>;
pub(super) struct Receipt {
    exit: Exit,
    next: Link,
}
impl Receipt {
    pub fn reserve(pid: u32, parent: u32) -> Result<Owned<Self>> {
        Owned::new(Self {
            exit: Exit {
                pid,
                parent,
                code: 0,
                name: "elf",
            },
            next: None,
        })
    }
}
pub(super) struct Pending([Link; 64]);
impl Pending {
    pub const fn new() -> Self {
        Self([const { None }; 64])
    }
    pub fn contains(&self, pid: u32) -> bool {
        self.has_exit(pid, None)
    }
    pub fn has_exit(&self, pid: u32, parent: Option<u32>) -> bool {
        let mut item = self.0[pid as usize % self.0.len()].as_deref();
        while let Some(node) = item {
            if node.exit.pid == pid && parent.is_none_or(|id| id == node.exit.parent) {
                return true;
            }
            item = node.next.as_deref();
        }
        false
    }
    pub fn push(&mut self, mut node: Owned<Receipt>, code: u8) {
        let i = node.exit.pid as usize % self.0.len();
        node.exit.code = code;
        node.next = self.0[i].take();
        self.0[i] = Some(node);
    }
    pub fn take(&mut self, parent: u32, pid: u32) -> Option<Exit> {
        let i = pid as usize % self.0.len();
        let mut link = &mut self.0[i];
        while let Some(node) = link.as_mut() {
            if node.exit.pid == pid && node.exit.parent == parent {
                let exit = node.exit;
                *link = node.next.take();
                return Some(exit);
            }
            link = &mut link.as_mut().unwrap().next;
        }
        None
    }
    pub fn discard(&mut self, parent: u32) {
        // Detach one at a time: never recursively drop a long chain.
        for head in &mut self.0 {
            let mut link = head;
            while let Some(node) = link.as_mut() {
                if node.exit.parent == parent {
                    *link = node.next.take();
                } else {
                    link = &mut link.as_mut().unwrap().next;
                }
            }
        }
    }
}

// One task belongs to at most one queue. Queue transitions never allocate,
// including waking a task or cancelling it with no free pages left.
pub(super) struct Queue {
    pub head: u32,
    tail: u32,
}
impl Queue {
    pub const fn new() -> Self {
        Self { head: 0, tail: 0 }
    }
    fn after(&mut self, t: &mut Table, pid: u32, prev: u32) {
        assert!(t[pid].task.links.is_none());
        let next = if prev == 0 {
            self.head
        } else {
            t[prev].task.links.unwrap().next
        };
        if prev == 0 {
            self.head = pid
        } else {
            t[prev].task.links.as_mut().unwrap().next = pid
        }
        if next == 0 {
            self.tail = pid
        } else {
            t[next].task.links.as_mut().unwrap().prev = pid
        }
        t[pid].task.links = Some(Links { prev, next });
    }
    pub fn push(&mut self, t: &mut Table, pid: u32) {
        self.after(t, pid, self.tail)
    }
    pub fn push_front(&mut self, t: &mut Table, pid: u32) {
        self.after(t, pid, 0)
    }
    pub fn sleep(&mut self, t: &mut Table, pid: u32, until: u64) {
        // Most deadlines are later than the previous one.
        let mut prev = self.tail;
        while prev != 0 && matches!(t[prev].task.state, State::Sleep(at) if at > until) {
            prev = t[prev].task.links.unwrap().prev;
        }
        self.after(t, pid, prev);
    }
    pub fn remove(&mut self, t: &mut Table, pid: u32) {
        let Links { prev, next } = t[pid].task.links.take().expect("task not queued");
        if prev == 0 {
            assert_eq!(self.head, pid);
            self.head = next
        } else {
            t[prev].task.links.as_mut().unwrap().next = next
        }
        if next == 0 {
            assert_eq!(self.tail, pid);
            self.tail = prev
        } else {
            t[next].task.links.as_mut().unwrap().prev = prev
        }
    }
    pub fn pop(&mut self, t: &mut Table) -> Option<u32> {
        let pid = self.head;
        if pid == 0 {
            return None;
        }
        self.remove(t, pid);
        Some(pid)
    }
}
