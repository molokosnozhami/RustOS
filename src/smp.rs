//! BIOS xAPIC. The BSP owns the scheduler, drivers and allocator. An AP
//! runs either an exclusive Ring 3 slice or a scoped kernel job, never both.
use crate::{idle, memory, Serial};
use core::{
    arch::{asm, global_asm, x86_64::__cpuid},
    ptr,
    sync::atomic::{AtomicBool, AtomicPtr, AtomicU8, AtomicUsize, Ordering::*},
};
global_asm!(include_str!("ap.S"));
unsafe extern "C" {
    static ap_start: u8;
    static ap_end: u8;
    static ap_gdt: u8;
}
const LAPIC: usize = 0xfee00000;
const WAKE: usize = 0xf1;
pub const RESCHEDULE: u64 = 0xf2;
const STACK: usize = 10; // tables + mailbox, RSP0, two 8 KiB ISTs, 16 KiB stack
const FREE: u8 = 0;
const RUN: u8 = 1;
const DONE: u8 = 2;
pub struct Topology([bool; 255]); // 0xff is the physical xAPIC broadcast ID
fn sum(bytes: &[u8]) -> u8 {
    bytes.iter().fold(0u8, |a, b| a.wrapping_add(*b))
}
unsafe fn table(addr: usize, tag: &[u8]) -> Option<&'static [u8]> {
    if !(0x400..=0xffff_ffdc).contains(&addr) {
        return None;
    }
    let p = addr as *const u8;
    if core::slice::from_raw_parts(p, 4) != tag {
        return None;
    }
    let n = p.add(4).cast::<u32>().read_unaligned() as usize;
    if !(36..=1 << 20).contains(&n) || addr + n > 1 << 32 {
        return None;
    }
    let t = core::slice::from_raw_parts(p, n);
    (sum(t) == 0).then_some(t)
}
// Called only with the loader's 4 GiB identity mapping.
pub unsafe fn discover() -> Topology {
    let mut ids = Topology([false; 255]);
    if __cpuid(1).edx & (1 << 9) == 0 {
        return ids;
    }
    let mut msr: u32;
    asm!("rdmsr",in("ecx")0x1bu32,out("eax")msr,out("edx") _);
    if msr as usize & 0xfffffc00 != LAPIC | 0x800 {
        return ids;
    }
    let ebda = (0x40e as *const u16).read() as usize * 16;
    for region in [ebda..ebda + 1024, 0xe0000..0x100000] {
        if region.start < 0x80000 || region.end > 0x100000 {
            continue;
        }
        for a in region.step_by(16) {
            let root = core::slice::from_raw_parts(a as *const u8, 20);
            if &root[..8] != b"RSD PTR " || sum(root) != 0 {
                continue;
            }
            let Some(rsdt) = table(
                u32::from_le_bytes(root[16..20].try_into().unwrap()) as usize,
                b"RSDT",
            ) else {
                continue;
            };
            for slot in rsdt[36..].as_chunks::<4>().0 {
                let Some(t) = table(u32::from_le_bytes(*slot) as usize, b"APIC") else {
                    continue;
                };
                if t.len() < 44 || t[36..40] != (LAPIC as u32).to_le_bytes() {
                    continue;
                }
                let mut entries = &t[44..];
                while entries.len() >= 2 {
                    let n = entries[1] as usize;
                    if n < 2 || n > entries.len() {
                        return Topology([false; 255]);
                    }
                    if entries[0] == 0 && n >= 8 && entries[4] & 1 != 0 && entries[3] != 255 {
                        ids.0[entries[3] as usize] = true
                    }
                    entries = &entries[n..];
                }
            }
        }
    }
    let from = ptr::addr_of!(ap_start) as usize;
    let n = ptr::addr_of!(ap_end) as usize - from;
    assert!(n <= 4096);
    ptr::copy_nonoverlapping(from as *const u8, 0x9000 as *mut u8, n);
    ids
}
fn read(r: usize) -> u32 {
    unsafe { ((LAPIC + r) as *const u32).read_volatile() }
}
fn write(r: usize, v: u32) {
    unsafe { ((LAPIC + r) as *mut u32).write_volatile(v) }
}
fn send(id: usize, bits: u32) {
    // The timer also sends IPIs. Do not let it overwrite the destination.
    let flags: usize;
    unsafe { asm!("pushfq", "pop {}", "cli",out(reg)flags) }
    while read(0x300) & 0x1000 != 0 {
        core::hint::spin_loop()
    }
    write(0x310, (id as u32) << 24);
    write(0x300, bits);
    if flags & 512 != 0 {
        idle::enable()
    }
}
pub fn eoi() {
    write(0xb0, 0);
}

#[repr(C)]
struct Local {
    tables: idle::CpuTables,
    slice: Slice,
}
const _: () = assert!(size_of::<Local>() <= memory::PAGE);

struct Slice {
    ctx: idle::Context,
    root: memory::Phys,
    addr: u64,
    pid: u32,
}
struct Job {
    body: usize,
    invoke: unsafe fn(usize, usize, usize),
    lanes: usize,
}
#[repr(align(64))]
struct Worker {
    local: AtomicPtr<Local>,
    state: AtomicU8,
    in_user: AtomicBool,
    ticks: AtomicUsize,
    sampled: AtomicUsize,
    slices: AtomicUsize,
    job: AtomicPtr<Job>,
    lane: AtomicUsize,
    runs: AtomicUsize,
}
static WORKERS: [Worker; 255] = [const {
    Worker {
        local: AtomicPtr::new(ptr::null_mut()),
        state: AtomicU8::new(FREE),
        in_user: AtomicBool::new(false),
        ticks: AtomicUsize::new(0),
        sampled: AtomicUsize::new(0),
        slices: AtomicUsize::new(0),
        job: AtomicPtr::new(ptr::null_mut()),
        lane: AtomicUsize::new(0),
        runs: AtomicUsize::new(0),
    }
}; 255];
static ONLINE: AtomicUsize = AtomicUsize::new(1);
static READY: AtomicUsize = AtomicUsize::new(0);
static IDS: [AtomicU8; 255] = [const { AtomicU8::new(0) }; 255];

unsafe extern "C" fn worker() -> ! {
    let id = (read(0x20) >> 24) as usize;
    let w = &WORKERS[id];
    let local = w.local.load(Acquire);
    let at = local as usize;
    idle::install_cpu(
        ptr::addr_of_mut!((*local).tables),
        [at + 8192, at + 16384, at + 24576],
    );
    for reg in [0x320, 0x350, 0x360, 0x370] {
        write(reg, 1 << 16)
    }
    write(0x80, 0);
    write(0xf0, 0x1ff);
    READY.store(id + 1, Release);
    loop {
        let p = w.job.load(Acquire);
        if !p.is_null() {
            let j = &*p;
            (j.invoke)(j.body, w.lane.load(Relaxed), j.lanes);
            w.runs.fetch_add(1, Relaxed);
            w.job.store(ptr::null_mut(), Release);
        } else if w.state.load(Acquire) == RUN {
            let slice = &mut (*local).slice;
            let old: usize;
            asm!("mov {}, cr3", "mov cr3, {}",out(reg)old,in(reg)slice.root.0,options(nostack));
            w.in_user.store(true, Release);
            slice.addr = idle::enter_user(&mut slice.ctx);
            w.in_user.store(false, Release);
            asm!("mov cr3, {}",in(reg)old,options(nostack));
            let preempted = slice.ctx.regs.vector == RESCHEDULE;
            if preempted {
                eoi();
            }
            // No reference to the slice or its address space survives DONE.
            w.state.store(DONE, Release);
            // The BSP may already be back in user mode or asleep, even
            // when this was a timer preemption. Wake it to refill the CPU.
            send(IDS[0].load(Relaxed) as usize, RESCHEDULE as u32);
        } else {
            asm!("sti", "hlt", "cli");
        }
    }
}
fn delay(ticks: u64) {
    let until = idle::now() + ticks;
    while idle::now() < until {
        unsafe { asm!("hlt") }
    }
}

pub fn start(ids: Topology) {
    if ids.0.iter().filter(|x| **x).count() < 2 || memory::paging::map_device(LAPIC, 4096).is_err()
    {
        Serial.write_str("SMP online=1\r\n");
        return;
    }
    let bsp = (read(0x20) >> 24) as usize;
    unsafe {
        IDS[0].store(bsp as u8, Relaxed);
        let root: usize;
        asm!("mov {}, cr3",out(reg)root);
        if root > u32::MAX as usize {
            return;
        }
        (0xa000 as *mut u32).write(root as u32);
        (0xa004 as *mut u32).write(if memory::stats().nx { 0x900 } else { 0x100 });
        (0xa010 as *mut usize).write(worker as *const () as usize);
        (0xa018 as *mut u16).write(23);
        (0xa01a as *mut u32).write_unaligned(
            (0x9000 + ptr::addr_of!(ap_gdt) as usize - ptr::addr_of!(ap_start) as usize) as u32,
        );
    }
    write(0xf0, read(0xf0) | 0x1ff);
    for (id, on) in ids.0.iter().enumerate() {
        if !on || id == bsp {
            continue;
        }
        let Ok(stack) = memory::Pages::ap_stack(STACK) else {
            break;
        };
        WORKERS[id]
            .local
            .store(stack.physical().0 as *mut Local, Release);
        unsafe { (0xa008 as *mut usize).write_volatile(stack.physical().0 + STACK * 4096) }
        core::mem::forget(stack); // includes a possible late AP after timeout
        READY.store(0, Release);
        send(id, 0xc500);
        delay(2);
        send(id, 0x8500);
        send(id, 0x4609);
        let at = idle::now();
        let mut retry = true;
        while READY.load(Acquire) != id + 1 && idle::now() - at < 25 {
            if retry && idle::now() - at >= 2 {
                send(id, 0x4609);
                retry = false
            }
            core::hint::spin_loop();
        }
        if READY.load(Acquire) != id + 1 {
            Serial.write_str("AP startup timeout\r\n");
            break;
        }
        let slot = ONLINE.load(Relaxed);
        IDS[slot].store(id as u8, Relaxed);
        ONLINE.store(slot + 1, Release);
    }
    report();
}
pub fn count() -> usize {
    ONLINE.load(Acquire)
}
fn id(lane: usize) -> usize {
    IDS[lane].load(Relaxed) as usize
}
fn cpu(lane: usize) -> &'static Worker {
    &WORKERS[id(lane)]
}
pub fn available(lane: usize) -> bool {
    cpu(lane).state.load(Acquire) == FREE
}
pub fn pending() -> bool {
    (1..count()).any(|lane| cpu(lane).state.load(Acquire) == DONE)
}
// BSP only. The sample belongs to the current PID until take() transfers
// it into the process record, even if the AP has already posted DONE.
pub fn unclaimed_ticks(lane: u8) -> u64 {
    cpu(lane as usize).sampled.load(Relaxed) as u64
}

// BSP only. The scheduler must not touch the user's pages, mutate its
// page tables or drop its Space until it reclaims this slot via take().
pub unsafe fn dispatch(lane: usize, pid: u32, root: memory::Phys, ctx: idle::Context) {
    let w = cpu(lane);
    assert!(lane != 0 && available(lane) && w.job.load(Acquire).is_null());
    ptr::addr_of_mut!((*w.local.load(Relaxed)).slice).write(Slice {
        pid,
        root,
        ctx,
        addr: 0,
    });
    w.slices.fetch_add(1, Relaxed);
    w.state.store(RUN, Release);
    send(id(lane), WAKE as u32);
}

pub struct ResultSlice {
    pub pid: u32,
    pub ctx: idle::Context,
    pub addr: u64,
    pub ticks: u64,
}
pub fn take(lane: usize, recall: bool) -> Option<ResultSlice> {
    let w = cpu(lane);
    if recall {
        // A reschedule IPI delivered to a still-sleeping worker would
        // just wake HLT and be consumed in Ring 0. Wait for the worker
        // to disable interrupts and commit to IRET, or to finish itself.
        while w.state.load(Acquire) == RUN {
            if w.in_user.load(Acquire) {
                send(id(lane), RESCHEDULE as u32);
                break;
            }
            core::hint::spin_loop()
        }
        while w.state.load(Acquire) == RUN {
            core::hint::spin_loop()
        }
    }
    if w.state.load(Acquire) != DONE {
        return None;
    }
    let slot = unsafe { &(*w.local.load(Relaxed)).slice };
    let result = ResultSlice {
        pid: slot.pid,
        ctx: slot.ctx,
        addr: slot.addr,
        ticks: w.sampled.swap(0, Relaxed) as u64,
    };
    w.state.store(FREE, Release);
    Some(result)
}

static PEAK: AtomicUsize = AtomicUsize::new(0);
static MULTI: AtomicUsize = AtomicUsize::new(0);
static AP_USER: AtomicUsize = AtomicUsize::new(0);
static AP_KERNEL: AtomicUsize = AtomicUsize::new(0);
pub fn bsp_slice() {
    cpu(0).slices.fetch_add(1, Relaxed);
}
pub fn ap_time() -> (u64, u64) {
    (AP_USER.load(Relaxed) as u64, AP_KERNEL.load(Relaxed) as u64)
}
// BSP PIT samples actual entries into enter_user, not queue length. This
// is also the single timebase for preemption on all APs.
pub fn tick(user: bool) {
    let mut active = usize::from(user);
    if user {
        cpu(0).ticks.fetch_add(1, Relaxed);
    }
    for lane in 1..count() {
        let w = cpu(lane);
        if w.in_user.load(Acquire) {
            active += 1;
            w.ticks.fetch_add(1, Relaxed);
            w.sampled.fetch_add(1, Relaxed);
            AP_USER.fetch_add(1, Relaxed);
            send(id(lane), RESCHEDULE as u32);
        } else if !w.job.load(Acquire).is_null() {
            AP_KERNEL.fetch_add(1, Relaxed);
        }
    }
    PEAK.fetch_max(active, Relaxed);
    if active > 1 {
        MULTI.fetch_add(1, Relaxed);
    }
}
fn number(n: usize) {
    if n >= 10 {
        number(n / 10)
    }
    Serial.write_byte(b'0' + (n % 10) as u8)
}
pub fn report() {
    Serial.write_str("SMP online=");
    number(count());
    Serial.write_str(" AP jobs:");
    for id in &IDS[1..count()] {
        Serial.write_str(" ");
        number(WORKERS[id.load(Relaxed) as usize].runs.load(Relaxed))
    }
    Serial.write_str("\r\n");
}
pub fn report_user(out: &mut impl core::fmt::Write) {
    let _ = write!(out, "SMP online={} AP jobs:", count());
    for lane in 1..count() {
        let _ = write!(out, " {}", cpu(lane).runs.load(Relaxed));
    }
    let _ = writeln!(
        out,
        "\nRing3 peak={} parallel_ticks={}",
        PEAK.load(Relaxed),
        MULTI.load(Relaxed)
    );
    for lane in 0..count() {
        let w = cpu(lane);
        let _ = writeln!(
            out,
            "CPU {} slices={} user_ticks={}",
            lane,
            w.slices.load(Relaxed),
            w.ticks.load(Relaxed)
        );
    }
}
pub fn checkpoint(key: u64, ms: u64) {
    Serial.write_str("Recovery #");
    number(key as usize);
    Serial.write_str(" ms=");
    number(ms as usize);
    Serial.write_str("\r\n");
    report();
}
// BSP-only, non-reentrant. The release/acquire handshakes keep the borrowed
// job live until all APs have stopped accessing it. Skip APs with outstanding slices.
pub fn parallel<F: Fn(usize, usize) + Sync>(limit: usize, body: F) {
    unsafe fn call<F: Fn(usize, usize)>(p: usize, i: usize, n: usize) {
        (*(p as *const F))(i, n)
    }
    let mut selected = [0u8; 255];
    let mut n = 1;
    for lane in 1..count() {
        if n >= limit {
            break;
        }
        if available(lane) {
            selected[n] = id(lane) as u8;
            n += 1;
        }
    }
    if n <= 1 {
        return body(0, 1);
    }
    let job = Job {
        body: ptr::addr_of!(body) as usize,
        invoke: call::<F>,
        lanes: n,
    };
    for (i, id) in selected[..n].iter().enumerate().skip(1) {
        let id = *id as usize;
        let w = &WORKERS[id];
        w.lane.store(i, Relaxed);
        w.job.store(ptr::addr_of!(job).cast_mut(), Release);
        send(id, WAKE as u32)
    }
    body(0, n);
    for &id in &selected[1..n] {
        let w = &WORKERS[id as usize];
        while !w.job.load(Acquire).is_null() {
            core::hint::spin_loop()
        }
    }
}
