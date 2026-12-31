//! BSP scheduler, one supervisor continuation, one user thread per process.
//! The kernel never schedules from an IRQ handler. User IRQs unwind to the
//! dispatcher and the next runnable task is chosen on the supervisor stack.
use crate::fs::{FileCursor, Result, Volume};
use crate::idle::{self, Context, TICK_MS};
use crate::memory::{
    self,
    paging::{Access, Space, Virt, BASE},
    PAGE,
};
use crate::smp;
use crate::storage::Disk;
use core::{
    arch::global_asm,
    cell::UnsafeCell,
    sync::atomic::{AtomicBool, Ordering},
};
global_asm!(include_str!("programs.S"));
unsafe extern "C" {
    static apps_start: u8;
    static apps_end: u8;
}
pub mod apps;
mod elf;
mod pcm;
mod table;
use memory::Owned;
use table::{Links, Queue, Table};
// Short, bounded diagnostic backlog. Does not reserve any process slots.
const FAULT_BACKLOG: usize = 32;
pub const SHELL: u32 = 1;
pub const NAMES: [&str; 19] = [
    "counter", "spin", "sleep", "event", "exit", "child", "parent", "orphan", "hello", "kernel",
    "stack", "code", "ud", "port", "cr3", "vga", "nx", "div", "reader",
];
pub const READER: usize = 18;
const CHILD: usize = 5;
const NONE: &str = "unknown PID";
const SERVICE: &str = "protected system task";
const STATUS_COUNT: usize = 64;

struct Resources {
    space: Space,
    reader: Option<Owned<Reader>>,
    app: Option<Owned<apps::App>>,
    kib: usize,
}
#[derive(Clone, Copy, PartialEq, Eq)]
enum State {
    Ready,
    Running(u8),
    Sleep(u64),
    Wait(u32),
    Event,
    File,
    Request,
    Park,
}
struct Task {
    ctx: Context,
    links: Option<Links>,
    last_sample: u64,
    interval: u64,
    deadline: u64,
    state: State,
    stopped: bool,
    event_pending: bool,
    ticks: u64,
    wake_late: u64,
    wakeups: u64,
}
impl Task {
    fn cpu_ticks(&self) -> u64 {
        self.ticks
            + match self.state {
                State::Running(lane) => smp::unclaimed_ticks(lane),
                _ => 0,
            }
    }
}
struct Process {
    order: Links,
    children: usize,
    unread: usize,
    pgid: u32,
    pid: u32,
    parent: u32,
    program: usize,
    resources: Resources,
    task: Task,
    cancel: bool,
}
impl Process {
    fn new(pid: u32, parent: u32, program: usize) -> Result<Self> {
        let image = core::ptr::addr_of!(apps_start) as usize;
        let size = core::ptr::addr_of!(apps_end) as usize - image;
        if size == 0 || size > PAGE || program >= NAMES.len() {
            return Err("invalid built-in image");
        }
        let mut space = Space::new()?;
        space.map_zero(Virt(BASE), Access::ReadWrite)?;
        space.with_active(|_| unsafe {
            core::ptr::copy_nonoverlapping(image as *const u8, BASE as *mut u8, size);
        });
        space.protect(Virt(BASE), Access::Execute)?;
        space.map_zero(Virt(BASE + PAGE), Access::ReadWrite)?;
        let sp = space.map_stack(2)?;
        let ctx = Context::new(BASE, sp.0, program as u64);
        Ok(Self::from_image(pid, parent, program, space, ctx, None))
    }
    fn name(&self) -> &'static str {
        NAMES.get(self.program).copied().unwrap_or("elf")
    }
    fn from_image(
        pid: u32,
        parent: u32,
        program: usize,
        space: Space,
        ctx: Context,
        app: Option<Owned<apps::App>>,
    ) -> Self {
        let kib = space.private_pages() * PAGE / 1024;
        Self {
            pid,
            parent,
            program,
            resources: Resources {
                space,
                kib,
                reader: None,
                app,
            },
            order: Links::default(),
            children: 0,
            unread: 0,
            pgid: pid,
            cancel: false,
            task: Task {
                links: None,
                last_sample: 0,
                interval: 0,
                deadline: 0,
                ctx,
                state: State::Ready,
                stopped: false,
                event_pending: false,
                ticks: 0,
                wake_late: 0,
                wakeups: 0,
            },
        }
    }
    fn row(&self) -> Row {
        Row {
            pid: self.pid,
            parent: self.parent,
            name: self.name(),
            kib: self.resources.kib,
            state: if self.cancel {
                "dying"
            } else if self.task.stopped {
                "stop"
            } else {
                match self.task.state {
                    State::Ready => "ready",
                    State::Running(_) => "run",
                    State::Sleep(_) => "sleep",
                    State::Wait(_) => "wait",
                    State::Event => "event",
                    State::File => "read",
                    State::Request => "call",
                    State::Park => "io",
                }
            },
            ticks: self.task.cpu_ticks(),
            interval: self.task.interval,
            progress: self.task.ctx.regs.r12,
            late: self.task.wake_late * TICK_MS,
            wakes: self.task.wakeups,
        }
    }
}
#[derive(Clone, Copy, Default)]
pub struct Row {
    pub pid: u32,
    pub parent: u32,
    pub name: &'static str,
    pub state: &'static str,
    pub ticks: u64,
    pub interval: u64,
    pub kib: usize,
    pub progress: u64,
    pub late: u64,
    pub wakes: u64,
}

#[derive(Clone, Copy)]
pub struct Exit {
    pub pid: u32,
    pub parent: u32,
    pub code: u8,
    pub name: &'static str,
}
#[derive(Clone, Copy)]
pub struct Fault {
    pub pid: u32,
    pub name: &'static str,
    pub addr: u64,
    pub rip: u64,
    pub vector: u64,
    pub error: u64,
    pub reason: &'static str,
}

pub struct Snapshot {
    pub active: usize,
    pub waiters: usize,
    pub statuses: usize,
    pub ticks: u64,
    pub user: u64,
    pub idle: u64,
    pub extra: u64,
    pub switches: u64,
    pub io_turns: u64,
    pub save: SaveStats,
    pub handles: usize,
    pub dropped: u64,
}
#[derive(Clone, Copy, Default)]
pub struct SaveStats {
    pub ticks: u64,
    pub max_gap: u64,
    pub requests: u64,
    pub turns: u64,
}

// Per-process read-only descriptor for the protected file. A cursor can
// survive journal commits because the shell cannot replace this file.
struct Reader {
    cursor: FileCursor,
    offset: usize,
}
pub enum Signal {
    Term,
    Kill,
    Stop,
    Continue,
    Wake,
}

// Only runnable tasks are rotated. Timers and disk requests have their own
// queues. Waiting for an event or a child needs no polling.
struct Scheduler {
    pcm: pcm::Device,
    procs: Table,
    ready: Queue,
    timers: Queue,
    files: Queue,
    requests: Queue,
    parked: Queue,
    io_deadline: u64,
    external: usize,
    reap_spools: bool,
    pending: table::Pending,
    exits: [Option<Exit>; STATUS_COUNT],
    tail: usize,
    next: u32,
    user: u64,
    idle: u64,
    extra: u64,
    switches: u64,
    last_turn: u64,
    io_turns: u64,
    gui_burst: u8,
    save: SaveStats,
    measuring: bool,
    previous_io: u64,
    notices: [Option<Fault>; FAULT_BACKLOG],
    output: [u8; 256],
    written: usize,
    dropped: u64,
}
impl Scheduler {
    const fn new() -> Self {
        Self {
            procs: Table::new(),
            pcm: pcm::Device::new(),
            ready: Queue::new(),
            timers: Queue::new(),
            files: Queue::new(),
            requests: Queue::new(),
            parked: Queue::new(),
            io_deadline: u64::MAX,
            external: 0,
            reap_spools: false,
            pending: table::Pending::new(),
            exits: [None; STATUS_COUNT],
            tail: 0,
            next: 2,
            user: 0,
            idle: 0,
            extra: 0,
            switches: 0,
            last_turn: 0,
            io_turns: 0,
            gui_burst: 0,
            save: SaveStats {
                ticks: 0,
                max_gap: 0,
                requests: 0,
                turns: 0,
            },
            measuring: false,
            previous_io: 0,
            notices: [None; FAULT_BACKLOG],
            output: [0; 256],
            written: 0,
            dropped: 0,
        }
    }
    fn enqueue(&mut self, pid: u32) {
        let p = &self.procs[pid];
        if p.task.stopped {
            return;
        }
        match p.task.state {
            State::Ready => self.ready.push(&mut self.procs, pid),
            State::Sleep(until) => self.timers.sleep(&mut self.procs, pid, until),
            State::Park => {
                self.io_deadline = self.io_deadline.min(apps::io_deadline(p.task.ctx.regs));
                self.parked.push(&mut self.procs, pid);
            }
            State::Request => self.requests.push(&mut self.procs, pid),
            State::File => self.files.push(&mut self.procs, pid),
            State::Wait(_) | State::Event | State::Running(_) => (),
        }
    }
    // Retry blocked I/O only on progress (including closing the last end).
    fn notify_io(&mut self) {
        self.io_deadline = u64::MAX;
        while let Some(id) = self.parked.pop(&mut self.procs) {
            self.procs[id].task.state = State::Request;
            self.enqueue(id);
        }
    }
    fn unlink(&mut self, pid: u32) {
        let p = &self.procs[pid];
        if p.task.links.is_none() {
            return;
        }
        match p.task.state {
            State::Sleep(_) => self.timers.remove(&mut self.procs, pid),
            State::Park => self.parked.remove(&mut self.procs, pid),
            State::Request => self.requests.remove(&mut self.procs, pid),
            State::File => self.files.remove(&mut self.procs, pid),
            _ => self.ready.remove(&mut self.procs, pid),
        }
    }
    fn status(&self, pid: u32) -> Option<usize> {
        self.exits
            .iter()
            .position(|e| e.is_some_and(|e| e.pid == pid))
    }
    fn next_pid(&mut self) -> u32 {
        // Never reuse a live PID or one with an outstanding exit record.
        loop {
            let pid = self.next;
            self.next = self.next.wrapping_add(1).max(2);
            if self.procs.get(pid).is_none()
                && self.status(pid).is_none()
                && !self.pending.contains(pid)
            {
                break pid;
            }
        }
    }
    fn spawn(&mut self, parent: u32, program: usize) -> Result<u32> {
        let pid = self.next_pid();
        // Process::new and Table::insert are both fallible. Until both
        // succeed the new address space has a single local owner.
        self.procs.insert(Process::new(pid, parent, program)?)?;
        if parent != SHELL {
            self.procs[parent].children += 1;
        }
        self.enqueue(pid);
        Ok(pid)
    }
    fn finish(&mut self, pid: u32, code: u8) {
        // Never free a page table still installed on another CPU.
        self.revoke(pid);
        let _ = self.pcm.release(pid);
        self.unlink(pid);
        let p = &self.procs[pid];
        let status = Exit {
            pid,
            parent: p.parent,
            code,
            name: p.name(),
        };
        let children = p.children;
        let external = p.program == NAMES.len();
        let owned_workers = p.resources.app.as_ref().is_some_and(|a| a.browser());
        let orphan = p.parent == SHELL && p.resources.app.as_ref().is_some_and(|a| a.batch != 0);
        self.reap_spools |= p.resources.app.as_ref().is_some_and(|a| a.spooling);
        if p.unread != 0 {
            self.pending.discard(pid);
        }
        let receipt = self.procs[pid]
            .resources
            .app
            .as_mut()
            .and_then(|a| a.receipt.take());
        if external {
            self.external -= 1;
        }
        self.procs.remove(pid);
        self.notify_io();
        if children != 0 {
            let mut id = self.procs.first;
            while id != 0 {
                let child = &mut self.procs[id];
                let next = child.order.next;
                if child.parent == pid {
                    child.parent = SHELL;
                    if owned_workers {
                        // Do not remove siblings while kill_frame or GROUP is
                        // traversing the table. Revoke and queue for clean exit.
                        let _ = self.signal(id, Signal::Term);
                    }
                }
                id = next;
            }
        }
        let mut consumed = false;
        if status.parent != SHELL {
            let parent = &mut self.procs[status.parent];
            parent.children -= 1;
            if parent.task.state == State::Wait(pid) {
                parent.task.state = State::Ready;
                parent.task.ctx.regs.rax = code as u64;
                self.enqueue(status.parent);
                consumed = true;
            }
        }
        for slot in &mut self.exits {
            if let Some(e) = slot {
                if e.parent == status.pid {
                    if external {
                        *slot = None;
                    } else {
                        e.parent = SHELL;
                    }
                }
            }
        }
        if consumed || orphan {
            return;
        }
        if let Some(node) = receipt {
            self.pending.push(node, code);
            self.procs[status.parent].unread += 1;
        } else {
            // The recovery monitor alone has a bounded diagnostic history.
            let n = (0..STATUS_COUNT)
                .map(|d| (self.tail + d) % STATUS_COUNT)
                .find(|&n| self.exits[n].is_none())
                .unwrap_or(self.tail);
            self.exits[n] = Some(status);
            self.tail = (n + 1) % STATUS_COUNT;
        }
    }
    fn wait(&mut self, parent: u32, pid: u32) -> Result<Option<Exit>> {
        if pid <= SHELL {
            return Err(SERVICE);
        }
        if parent != SHELL && self.procs[parent].unread != 0 {
            if let Some(exit) = self.pending.take(parent, pid) {
                self.procs[parent].unread -= 1;
                return Ok(Some(exit));
            }
        }
        if let Some(i) = self.status(pid) {
            if self.exits[i].unwrap().parent != parent {
                return Err("not a child");
            }
            return Ok(self.exits[i].take());
        }
        let proc = self.procs.get(pid).ok_or(NONE)?;
        if proc.parent != parent {
            return Err("not a child");
        }
        if proc.task.stopped && !proc.cancel && parent == SHELL {
            return Err("task stopped, use cont or kill");
        }
        Ok(None)
    }
    fn signal(&mut self, pid: u32, sig: Signal) -> Result<()> {
        if pid <= SHELL {
            return Err(SERVICE);
        }
        if self.status(pid).is_some() {
            return Err("process already exited");
        }
        let p = self.procs.get(pid).ok_or(NONE)?;
        if p.cancel && !matches!(sig, Signal::Kill) {
            return Err("termination pending");
        }
        match sig {
            Signal::Kill => self.finish(pid, 137),
            Signal::Term => {
                self.revoke(pid);
                self.unlink(pid);
                // Disarm a pending child wait before queueing termination.
                // A concurrent child exit must not enqueue the parent twice.
                let p = &mut self.procs[pid];
                p.cancel = true;
                p.task.state = State::Ready;
                self.ready.push_front(&mut self.procs, pid);
            }
            Signal::Stop => {
                self.unlink(pid);
                self.procs[pid].task.stopped = true;
                self.sync_user(pid);
            }
            Signal::Continue => {
                if p.task.stopped {
                    self.procs[pid].task.stopped = false;
                    self.enqueue(pid);
                }
            }
            Signal::Wake => {
                if p.task.state == State::Event {
                    let t = &mut self.procs[pid].task;
                    t.ctx.regs.rax = 0;
                    t.state = State::Ready;
                    self.enqueue(pid);
                } else if p.program == 3 && matches!(p.task.state, State::Ready | State::Running(_))
                {
                    self.procs[pid].task.event_pending = true;
                } else {
                    return Err("not waiting for event");
                }
            }
        }
        Ok(())
    }
    fn syscall(&mut self, i: u32) {
        let p = &self.procs[i];
        let pid = p.pid;
        let arg = p.task.ctx.regs.rdi;
        let value = match p.task.ctx.regs.rax {
            1 => return self.finish(i, arg as u8),
            2 => {
                let delay = arg.clamp(1, 86_400_000).div_ceil(TICK_MS);
                self.procs[i].task.state = State::Sleep(idle::now() + delay);
                0
            }
            3 => pid as u64,
            4 if matches!(arg, 10 | 32..=126) => {
                if self.written == self.output.len() {
                    self.dropped += 1;
                    u64::MAX
                } else {
                    self.output[self.written] = arg as u8;
                    self.written += 1;
                    1
                }
            }
            5 if arg <= u32::MAX as u64 => match self.wait(pid, arg as u32) {
                Ok(Some(e)) => e.code as u64,
                Ok(None) => {
                    self.procs[i].task.state = State::Wait(arg as u32);
                    return;
                }
                Err(_) => u64::MAX,
            },
            6 => self.spawn(pid, CHILD).map_or(u64::MAX, u64::from),
            7 => {
                let task = &mut self.procs[i].task;
                if !core::mem::take(&mut task.event_pending) {
                    task.state = State::Event;
                    return;
                }
                0
            }
            8 if p.resources.reader.is_some() => {
                self.procs[i].task.state = State::File;
                return;
            }
            _ => u64::MAX,
        };
        self.procs[i].task.ctx.regs.rax = value;
    }
    fn exception(&mut self, i: u32, addr: u64) {
        let p = &self.procs[i];
        let f = &p.task.ctx.regs;
        if matches!(f.vector, 2 | 8 | 18) || f.cs != 0x2b || (f.vector == 14 && f.error & 8 != 0) {
            idle::fatal(f, addr)
        }
        let fault = Fault {
            pid: p.pid,
            name: p.name(),
            addr,
            rip: f.rip,
            vector: f.vector,
            error: f.error,
            reason: idle::reason(f),
        };
        if let Some(slot) = self.notices.iter_mut().find(|f| f.is_none()) {
            *slot = Some(fault)
        } else {
            self.dropped += 1
        }
        self.finish(
            i,
            match fault.vector {
                6 => 132,
                0 | 16 | 19 => 136,
                _ => 139,
            },
        );
    }
    fn due(&self, now: u64) -> bool {
        self.timers.head != 0
            && matches!(self.procs[self.timers.head].task.state, State::Sleep(t) if t <= now)
    }
    // Called on the sole supervisor continuation. take() waits for the AP
    // to restore the kernel CR3 before letting us touch the space again.
    fn reclaim(&mut self, lane: usize, recall: bool) -> Option<(u32, u64)> {
        let slice = smp::take(lane, recall)?;
        let task = &mut self.procs[slice.pid].task;
        assert!(task.state == State::Running(lane as u8));
        task.state = State::Ready;
        task.ctx = slice.ctx;
        task.ticks += slice.ticks;
        Some((slice.pid, slice.addr))
    }
    fn revoke(&mut self, pid: u32) {
        if let State::Running(lane) = self.procs[pid].task.state {
            assert_eq!(self.reclaim(lane as usize, true).unwrap().0, pid);
        }
    }
    fn sync_user(&mut self, pid: u32) {
        if let Some(State::Running(lane)) = self.procs.get(pid).map(|p| p.task.state) {
            let (id, addr) = self.reclaim(lane as usize, true).unwrap();
            assert_eq!(id, pid);
            self.complete(id, addr);
        }
    }
    fn complete(&mut self, i: u32, addr: u64) {
        let p = &mut self.procs[i];
        let f = &mut p.task.ctx.regs;
        if f.rsp >= 1 << 47 || f.rip >= 1 << 47 {
            // A noncanonical stack on entry must never fault IRETQ at CPL0.
            self.finish(i, 139);
            return;
        }
        match f.vector {
            32..48 | smp::RESCHEDULE => (),
            128 | 129 if p.resources.app.is_some() => {
                if (f.vector == 129) != p.resources.space.linux() {
                    f.rax = apps::abi::ENOSYS.wrapping_neg();
                } else {
                    p.task.state = State::Request;
                }
            }
            128 => self.syscall(i),
            _ => self.exception(i, addr),
        }
        if self.procs.get(i).is_some() {
            self.enqueue(i)
        }
    }
    fn prepare(&mut self, now: u64) -> Option<u32> {
        let i = self.ready.pop(&mut self.procs)?;
        let p = &mut self.procs[i];
        if p.cancel {
            self.finish(i, 143);
            return None;
        }
        if p.task.deadline != 0 {
            p.task.wakeups += 1;
            p.task.wake_late = p.task.wake_late.max(now - p.task.deadline);
            p.task.deadline = 0;
        }
        self.switches += 1;
        Some(i)
    }
    fn turn(&mut self, now: u64) -> bool {
        let mut progress = false;
        for lane in 1..smp::count() {
            if let Some((pid, addr)) = self.reclaim(lane, false) {
                self.complete(pid, addr);
                progress = true;
            }
        }
        // Only the PCM owner waiting for space needs a timer retry. No
        // device service from IRQ, and do not wake other parked processes.
        if let Some(pid) = self.pcm.wake(now) {
            let t = &self.procs[pid].task;
            if t.state == State::Park && t.ctx.regs.rax == apps::abi::SYS_WAIT_ANY {
                self.unlink(pid);
                self.procs[pid].task.state = State::Request;
                self.enqueue(pid);
                progress = true;
            }
        }
        // An early stale minimum (stop/kill) costs one scan. Do not retry
        // unrelated requests on each PIT tick or each network maintenance pass.
        let ms = now * TICK_MS;
        if ms >= self.io_deadline {
            self.io_deadline = u64::MAX;
            let mut id = self.parked.head;
            while id != 0 {
                let t = &self.procs[id].task;
                let next = t.links.as_ref().unwrap().next;
                let deadline = apps::io_deadline(t.ctx.regs);
                if ms >= deadline {
                    self.unlink(id);
                    self.procs[id].task.state = State::Request;
                    self.enqueue(id);
                    progress = true;
                } else {
                    self.io_deadline = self.io_deadline.min(deadline);
                }
                id = next;
            }
        }
        while self.due(now) {
            let pid = self.timers.pop(&mut self.procs).unwrap();
            let t = &mut self.procs[pid].task;
            let State::Sleep(at) = t.state else {
                unreachable!()
            };
            t.deadline = at;
            t.state = State::Ready;
            self.enqueue(pid);
        }
        if self.ready.head == 0 {
            return progress;
        }
        let Some(i) = self.prepare(now) else {
            return true;
        };
        for lane in 1..smp::count() {
            if self.ready.head == 0 {
                break;
            }
            if !smp::available(lane) {
                continue;
            }
            let Some(pid) = self.prepare(now) else {
                continue;
            };
            let p = &mut self.procs[pid];
            p.task.state = State::Running(lane as u8);
            unsafe {
                smp::dispatch(lane, pid, p.resources.space.root(), p.task.ctx);
            }
        }
        smp::bsp_slice();
        let p = &mut self.procs[i];
        let ctx = &mut p.task.ctx;
        let space = &mut p.resources.space;
        let addr = if space.linux() {
            let (returned, addr) = unsafe { memory::paging::enter_linux(space.root(), *ctx) };
            *ctx = returned;
            addr
        } else {
            space.with_active(|_| unsafe { idle::enter_user(ctx) })
        };
        let v = ctx.regs.vector;
        if (32..48).contains(&v) {
            unsafe { idle::irq(v, true) }
            if v == 32 {
                p.task.ticks += 1;
                self.user += 1
            }
        }
        if v == smp::RESCHEDULE {
            smp::eoi();
        }
        idle::enable();
        self.last_turn = idle::now();
        self.complete(i, addr);
        true
    }
    fn snapshot(&mut self, sample: bool) -> Snapshot {
        // The BSP alone updates the samples from the PIT interrupt. Read
        // a single sampling interval, even if an IRQ interrupts the copy.
        let (ticks, ap_user, ap_kernel) = loop {
            let ticks = idle::now();
            let (user, kernel) = smp::ap_time();
            if ticks == idle::now() {
                break (ticks, user, kernel);
            }
        };
        let capacity = ticks * (smp::count() - 1) as u64;
        let mut s = Snapshot {
            active: self.procs.len,
            waiters: 0,
            statuses: self.exits.iter().flatten().count(),
            ticks,
            user: self.user + ap_user,
            idle: self.idle + capacity - ap_user - ap_kernel,
            extra: self.extra,
            switches: self.switches,
            io_turns: self.io_turns,
            save: self.save,
            handles: 0,
            dropped: self.dropped,
        };
        self.procs.visit_mut(|p| {
            s.statuses += p.unread;
            if sample {
                let ticks = p.task.cpu_ticks();
                p.task.interval = ticks - p.task.last_sample;
                p.task.last_sample = ticks;
            }
            if let Some(app) = &p.resources.app {
                s.handles += app.handles()
            }
            if p.resources.reader.is_some() {
                s.handles += 1;
            }
            if !matches!(p.task.state, State::Ready | State::Running(_)) && !p.task.stopped {
                s.waiters += 1;
            }
        });
        s
    }
}

// Sole owner is the supervisor continuation. IRQs never acquire this guard.
// The check catches accidental recursion at future kernel scheduling points.
struct Global(UnsafeCell<Scheduler>);
unsafe impl Sync for Global {}
static GLOBAL: Global = Global(UnsafeCell::new(Scheduler::new()));
static IN_USE: AtomicBool = AtomicBool::new(false);
fn with<T>(f: impl FnOnce(&mut Scheduler) -> T) -> T {
    assert!(!IN_USE.swap(true, Ordering::Acquire), "scheduler reentry");
    let r = f(unsafe { &mut *GLOBAL.0.get() });
    IN_USE.store(false, Ordering::Release);
    r
}
pub fn snapshot() -> Snapshot {
    with(|s| s.snapshot(false))
}
pub fn sample() -> Snapshot {
    with(|s| s.snapshot(true))
}
pub fn rows(start: usize, count: usize, mut emit: impl FnMut(Row)) {
    // Stream one copy at a time; no table borrow across console output.
    with(|s| {
        let t = &mut s.procs;
        t.listing = t.first;
        for _ in 0..start {
            if t.listing == 0 {
                break;
            }
            t.listing = t[t.listing].order.next;
        }
    });
    for n in 0..count {
        if n != 0 && n % 16 == 0 {
            if idle::cancel_wait() {
                break;
            }
            checkpoint();
        }
        let Some(row) = with(|s| {
            let t = &mut s.procs;
            let p = t.get(t.listing)?;
            let row = p.row();
            t.listing = p.order.next;
            Some(row)
        }) else {
            break;
        };
        emit(row);
    }
}
pub fn spawn(program: usize) -> Result<u32> {
    with(|s| s.spawn(SHELL, program))
}
pub fn start_reader(volume: &mut Volume<Disk>) -> Result<u32> {
    let cursor = volume.open_cursor(crate::fs::KERNEL_PATH)?;
    let reader = Owned::new(Reader { cursor, offset: 0 })?;
    with(|s| {
        let pid = s.spawn(SHELL, READER)?;
        s.procs[pid].resources.reader = Some(reader);
        Ok(pid)
    })
}

// No scheduler borrow across the synchronous transfer. Disk checkpoints
// may run other contexts but cannot service a second request or kill us.
fn poll_file(volume: &mut Volume<Disk>) {
    let request = with(|s| {
        let pid = s.files.pop(&mut s.procs)?;
        Some((pid, s.procs[pid].resources.reader.take().unwrap()))
    });
    let Some((pid, mut reader)) = request else {
        return;
    };
    let r = &mut *reader;
    let bytes = if r.offset == r.cursor.len {
        0
    } else {
        r.cursor.chunk(volume, r.offset).map_or(u64::MAX, |chunk| {
            r.offset += chunk.len();
            chunk.len() as u64
        })
    };
    with(|s| {
        let p = &mut s.procs[pid];
        p.task.ctx.regs.rax = bytes;
        p.task.state = State::Ready;
        p.resources.reader = Some(reader);
        s.enqueue(pid);
    });
}
pub fn signal(pid: u32, sig: Signal) -> Result<()> {
    with(|s| s.signal(pid, sig))
}
pub fn wait(pid: u32) -> Result<Option<Exit>> {
    with(|s| s.wait(SHELL, pid))
}
pub fn history() -> [Option<Exit>; STATUS_COUNT] {
    with(|s| s.exits)
}
pub fn fault() -> Option<Fault> {
    with(|s| {
        s.notices
            .iter_mut()
            .find(|f| f.is_some())
            .and_then(Option::take)
    })
}
pub fn output(buf: &mut [u8; 256]) -> usize {
    with(|s| {
        let n = s.written;
        buf[..n].copy_from_slice(&s.output[..n]);
        s.written = 0;
        n
    })
}
pub fn active(pid: u32) -> bool {
    with(|s| s.procs.get(pid).is_some())
}

// No scheduler borrow or other critical section spans HLT.
pub fn service(deadline: u64, volume: Option<&mut Volume<Disk>>, defer_input: bool) {
    crate::usb::poll();
    if crate::net::poll() {
        with(Scheduler::notify_io);
    }
    if let Some(v) = volume {
        poll_file(v)
    }
    let before = idle::now();
    if before >= deadline || (!defer_input && idle::pending()) {
        return;
    }
    if !with(|s| s.turn(before)) && idle::wait_since(before, defer_input) {
        let now = idle::now();
        let input = idle::pending();
        with(|s| {
            s.idle += now - before;
            if !input && now < deadline && !s.due(now) {
                s.extra += 1;
            }
        });
    }
}
pub fn run_one() -> bool {
    with(|s| s.turn(idle::now()))
}

// Long supervisor work yields after a tick, between complete disk requests
// or output chunks. Ring 3 has no syscall into RustFS or the disk driver.
pub fn checkpoint() {
    let now = idle::now();
    with(|s| {
        if now > s.last_turn {
            s.last_turn = now;
            s.turn(now);
        }
    });
}
pub fn disk_checkpoint() {
    let now = idle::now();
    with(|s| {
        if s.measuring {
            s.save.max_gap = s.save.max_gap.max(now - s.previous_io);
            s.save.requests += 1;
        }
        if now > s.last_turn {
            s.last_turn = now;
            if s.turn(now) {
                s.io_turns += 1
            }
        }
        s.previous_io = idle::now();
    });
}
pub fn measure_save<T>(save: impl FnOnce() -> T) -> T {
    let (start, turns) = with(|s| {
        s.measuring = true;
        s.save = SaveStats::default();
        s.previous_io = idle::now();
        (s.previous_io, s.io_turns)
    });
    let result = save();
    with(|s| {
        s.measuring = false;
        s.save.ticks = idle::now() - start;
        s.save.turns = s.io_turns - turns;
    });
    result
}
fn test_baseline() -> Result<(Snapshot, memory::Stats)> {
    let base = snapshot();
    if base.active != 0 {
        return Err("finish other tasks first");
    }
    let mem = memory::stats();
    if base.statuses == STATUS_COUNT {
        return Err("collect at least one exit status first");
    }
    Ok((base, mem))
}
pub fn stress() -> Result<()> {
    let (base, mem) = test_baseline()?;
    for iteration in 0..1000 {
        let sleeper = iteration % 4 == 0;
        let pid = spawn(if sleeper { 2 } else { 4 })?;
        if sleeper {
            while with(|s| s.ready.head != 0) {
                run_one();
            }
            signal(pid, Signal::Term)?;
        }
        while active(pid) {
            run_one();
        }
        if wait(pid)?.map(|e| e.code) != Some(if sleeper { 143 } else { 42 }) {
            return Err("bad exit status");
        }
    }
    check_restored(base, mem)
}

// Diagnostic image only. Each process enters Ring 3 and waits for an
// event. No extra vector of PIDs (which itself could run out of memory).
#[cfg(feature = "memory-test")]
pub fn capacity() -> Result<(usize, usize)> {
    let (base, mem) = test_baseline()?;
    let first = || with(|s| s.procs.first);
    let result = (|| {
        let mut count = 0;
        loop {
            match spawn(3) {
                Ok(_) => {
                    count += 1;
                    while run_one() {}
                }
                Err(memory::OOM) => break,
                Err(e) => return Err(e),
            }
        }
        let peak = snapshot();
        let free = memory::stats().free;
        if count == 0 || peak.active != count || peak.waiters != count {
            return Err("unexpected live task count");
        }
        // Wake the oldest task (deep in a bucket chain) under pressure.
        let pid = first();
        signal(pid, Signal::Wake)?;
        while run_one() {}
        if wait(pid)?.map(|e| e.code) != Some(17) {
            return Err("event delivery failed");
        }
        spawn(3)?;
        while run_one() {}
        if snapshot().waiters != count || memory::stats().free != free {
            return Err("process memory not reused");
        }
        Ok((count, free))
    })();
    while first() != 0 {
        let pid = first();
        signal(pid, Signal::Kill)?;
        wait(pid)?;
    }
    check_restored(base, mem)?;
    result
}

fn check_restored(base: Snapshot, mem: memory::Stats) -> Result<()> {
    let end = snapshot();
    let after = memory::stats();
    if (
        mem.free,
        mem.tables,
        mem.heap_bytes,
        base.active,
        base.waiters,
        base.statuses,
        base.handles,
    ) != (
        after.free,
        after.tables,
        after.heap_bytes,
        end.active,
        end.waiters,
        end.statuses,
        end.handles,
    ) {
        return Err("resource leak");
    }
    Ok(())
}
