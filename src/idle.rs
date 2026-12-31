//! Per-CPU interrupt boundary. Network IRQs only latch device causes.
//! No allocator, disk, process table, or console on a resumable IRQ path.
use crate::{inb, outb, Serial, COM1};
use core::arch::{asm, global_asm};
use core::cell::UnsafeCell;
use core::ptr::addr_of_mut;
use core::sync::atomic::{AtomicU64, Ordering::Relaxed};

global_asm!(include_str!("traps.S"));

#[derive(Default, Copy, Clone)]
#[repr(C)]
pub struct Frame {
    pub r15: u64,
    pub r14: u64,
    pub r13: u64,
    pub r12: u64,
    pub r11: u64,
    pub r10: u64,
    pub r9: u64,
    pub r8: u64,
    pub rbp: u64,
    pub rdi: u64,
    pub rsi: u64,
    pub rdx: u64,
    pub rcx: u64,
    pub rbx: u64,
    pub rax: u64,
    pub vector: u64,
    pub error: u64,
    pub rip: u64,
    pub cs: u64,
    pub flags: u64,
    pub rsp: u64,
    pub ss: u64,
}

#[derive(Copy, Clone)]
#[repr(C, align(16))]
pub struct Context {
    fx: [u8; 512],
    pub regs: Frame,
    pub fs_base: u64,
}
const _: () = {
    assert!(size_of::<Frame>() == 22 * 8);
    assert!(core::mem::offset_of!(Frame, cs) == 18 * 8);
    assert!(core::mem::offset_of!(Context, regs) == 512);
    assert!(core::mem::offset_of!(Context, fs_base) == 688);
};

impl Context {
    pub fn new(ip: usize, sp: usize, arg: u64) -> Self {
        let mut fx = [0; 512];
        fx[..2].copy_from_slice(&0x037fu16.to_le_bytes());
        fx[24..28].copy_from_slice(&0x1f80u32.to_le_bytes());
        Self {
            fx,
            fs_base: 0,
            regs: Frame {
                rip: ip as u64,
                rsp: sp as u64,
                cs: 0x2b,
                ss: 0x23,
                flags: 0x202,
                rdi: arg,
                ..Frame::default()
            },
        }
    }
}

unsafe extern "C" {
    static trap_vectors: [u64; 50];
    fn ap_wake();
    fn ap_irq();
    fn linux_entry();
    // Requires a valid user frame and its CR3. Returns CR2 with IF clear.
    pub fn enter_user(context: *mut Context) -> u64;
}

#[repr(C, packed)]
struct Descriptor {
    limit: u16,
    base: u64,
}
static mut IDT: [[u32; 4]; 256] = [[0; 4]; 256];
#[repr(C, align(16))]
pub struct CpuTables {
    gdt: [u64; 10],
    // Outside the GDT limit; addressed by traps.S via GDTR and SWAPGS.
    continuation: usize,
    syscall_stack: usize,
    user_rsp: usize,
    tss: [u8; 104],
}
const _: () = {
    assert!(core::mem::offset_of!(CpuTables, continuation) == 80);
    assert!(core::mem::offset_of!(CpuTables, syscall_stack) == 88);
    assert!(core::mem::offset_of!(CpuTables, user_rsp) == 96);
};
const TEMPLATE: CpuTables = CpuTables {
    gdt: [
        0,
        0x00cf9a000000ffff,
        0x00cf92000000ffff,
        0x00af9a000000ffff,
        0x00cff2000000ffff,
        0x00affa000000ffff,
        0,
        0,
        0x00af9a000000ffff, // SYSCALL CS=0x40
        0x00cf92000000ffff, // SYSCALL SS=0x48
    ],
    continuation: 0,
    syscall_stack: 0,
    user_rsp: 0,
    tss: [0; 104],
};
static mut BSP: CpuTables = TEMPLATE;

pub const TICK_MS: u64 = 10;
static TICKS: AtomicU64 = AtomicU64::new(0);
pub static PS2_BYTES: AtomicU64 = AtomicU64::new(0);
pub fn now() -> u64 {
    TICKS.load(Relaxed)
}
pub fn enable() {
    unsafe { asm!("sti", options(nostack)) }
}

const CAP: usize = 32768; // a pasted 16 KiB command plus its terminator
#[derive(Clone, Copy)]
pub enum Input {
    Serial(u8),
    Scan(u8),
    Mouse(u8),
    PointerLost,
    Overflow,
}
struct Queue {
    data: [Input; CAP],
    head: usize,
    count: usize,
    lost: u64,
    generation: u64,
    ctrl: bool,
}
impl Queue {
    fn push(&mut self, mut item: Input) {
        self.generation = self.generation.wrapping_add(1);
        if let Input::Scan(code) = item {
            if code & 127 == 0x1d {
                self.ctrl = code < 128
            }
            if self.ctrl && matches!(code, 0x2e | 0x2c) && !crate::video::active() {
                item = Input::Serial(if code == 0x2c { 26 } else { 3 })
            }
        }
        if self.count == CAP {
            // Drop the backlog explicitly. Never execute a command spliced
            // together from the two sides of an overrun.
            self.lost += self.count as u64;
            self.head = 0;
            self.count = 1;
            self.data[0] = Input::Overflow;
        }
        self.data[(self.head + self.count) % CAP] = item;
        self.count += 1;
    }
}
// Only accessed with IF=0. Neither NMIs nor fatal traps access this storage.
struct Shared(UnsafeCell<Queue>);
unsafe impl Sync for Shared {}
static INPUT: Shared = Shared(UnsafeCell::new(Queue {
    data: [Input::Serial(0); CAP],
    head: 0,
    count: 0,
    lost: 0,
    generation: 0,
    ctrl: false,
}));

fn with_queue<T>(f: impl FnOnce(&mut Queue) -> T) -> T {
    unsafe {
        let flags: usize;
        asm!("pushfq","pop {}","cli",out(reg)flags);
        let result = f(&mut *INPUT.0.get());
        if flags & 512 != 0 {
            enable()
        }
        result
    }
}
pub fn inject(item: Input) {
    with_queue(|q| q.push(item))
}
pub fn mouse_packet(packet: [u8; 4]) {
    with_queue(|q| {
        for &b in &packet[..crate::video::packet_bytes()] {
            q.push(Input::Mouse(b))
        }
    })
}
// Inspect queue occupancy and the producer sequence under the same CLI.
// Popping one byte does not turn the rest of the same paste into a new IRQ.
pub fn pending_generation() -> Option<u64> {
    with_queue(|q| (q.count != 0).then_some(q.generation))
}
pub fn pending() -> bool {
    with_queue(|q| q.count != 0)
}
pub fn group_key() -> Option<u8> {
    with_queue(|q| {
        for i in 0..q.count {
            if let Input::Serial(b @ (3 | 26)) = q.data[(q.head + i) % CAP] {
                q.head = (q.head + i + 1) % CAP;
                q.count -= i + 1;
                return Some(b);
            }
        }
        None
    })
}
pub fn cancel_wait() -> bool {
    // Leave typeahead intact. A PS/2 key release or the LF after a CR
    // must not obstruct the cancel key.
    with_queue(|q| {
        let Some(n) = (0..q.count).find(|&n| {
            let key = q.data[(q.head + n) % CAP];
            matches!(key, Input::Scan(0x10) | Input::Serial(3))
                || (matches!(key, Input::Serial(b'q' | b'Q')) && (n == 0 || n + 1 == q.count))
        }) else {
            return false;
        };
        for i in n..q.count - 1 {
            q.data[(q.head + i) % CAP] = q.data[(q.head + i + 1) % CAP];
        }
        q.count -= 1;
        true
    })
}
pub fn lost() -> u64 {
    with_queue(|q| q.lost)
}
pub fn pop() -> Option<Input> {
    with_queue(|q| {
        if q.count == 0 {
            return None;
        }
        let b = q.data[q.head];
        q.head = (q.head + 1) % CAP;
        q.count -= 1;
        Some(b)
    })
}

// Caller found no runnable work at 'tick'. Recheck both wake sources under
// CLI. STI's interrupt shadow includes HLT. No queue borrow spans the sleep.
pub fn wait_since(tick: u64, defer_input: bool) -> bool {
    unsafe {
        asm!("cli", options(nostack));
        if now() == tick
            && !crate::net::irq_pending()
            && !crate::smp::pending()
            && (defer_input || (*INPUT.0.get()).count == 0)
        {
            asm!("sti", "hlt", options(nostack));
            true
        } else {
            enable();
            false
        }
    }
}

pub fn has_syscall() -> bool {
    use core::arch::x86_64::__cpuid;
    __cpuid(0x80000000).eax >= 0x80000001 && (__cpuid(0x80000001).edx & (1 << 11)) != 0
}

unsafe fn syscall_init(cpu: *mut CpuTables, stack: usize) {
    unsafe fn wrmsr(n: u32, v: u64) {
        asm!("wrmsr", in("ecx") n, in("eax") v as u32, in("edx") (v >> 32) as u32, options(nostack));
    }
    (*cpu).syscall_stack = stack;
    wrmsr(0xc0000102, cpu as u64); // KERNEL_GS_BASE; user FSGSBASE stays disabled
    wrmsr(0xc0000081, 0x40 << 32); // STAR, return uses IRETQ, not SYSRET
    wrmsr(0xc0000082, linux_entry as *const () as u64);
    wrmsr(0xc0000084, 0x47700); // FMASK: TF IF DF IOPL NT AC
    asm!("rdmsr", "or eax, 1", "wrmsr", in("ecx") 0xc0000080u32,
         out("eax") _, out("edx") _, options(nostack));
}

// Each AP owns this allocation until shutdown. Only the BSP populates the IDT.
pub unsafe fn install_cpu(cpu: *mut CpuTables, tops: [usize; 3]) {
    cpu.write(TEMPLATE);
    // Eager FXSAVE covers the complete enabled FP state. No AVX/OSXSAVE,
    // no user FSGSBASE. Set MP, NE and clear TS/EM.
    asm!("mov rax, cr0","and rax, -13","or rax, 0x22","mov cr0, rax",
             "mov rax, cr4","and rax, -327681","or rax, 0x600","mov cr4, rax",
             "fninit",out("rax") _,options(nostack));
    let tss = addr_of_mut!((*cpu).tss).cast::<u8>();
    for (off, top) in [4, 36, 44].into_iter().zip(tops) {
        tss.add(off).cast::<u64>().write_unaligned(top as u64);
    }
    // I/O bitmap starts beyond the descriptor limit: deny all Ring 3 I/O.
    tss.add(102).cast::<u16>().write_unaligned(104);
    let base = tss as u64;
    let gdt = addr_of_mut!((*cpu).gdt).cast::<u64>();
    gdt.add(6)
        .write(103 | ((base & 0xffffff) << 16) | (0x89 << 40) | ((base & 0xff000000) << 32));
    gdt.add(7).write(base >> 32);
    let gdtr = Descriptor {
        limit: (size_of::<[u64; 10]>() - 1) as u16,
        base: gdt as u64,
    };
    asm!("lgdt [{}]","mov ax, 0x30","ltr ax",in(reg)&gdtr,out("ax") _,options(nostack));
    // The AP trampoline used CS=8. Reload CS before taking any IRQ.
    asm!("push 0x18","lea rax,[rip+2f]","push rax","retfq","2:",out("rax") _);
    let idtr = Descriptor {
        limit: 256 * 16 - 1,
        base: addr_of_mut!(IDT) as u64,
    };
    asm!("lidt [{}]",in(reg)&idtr,options(nostack,preserves_flags));
    if has_syscall() { syscall_init(cpu, tops[0]); }
}
pub fn init() {
    unsafe {
        let idt = addr_of_mut!(IDT).cast::<[u32; 4]>();
        for (i, &addr) in trap_vectors.iter().enumerate() {
            let v = match i {
                48 => 128,
                49 => crate::smp::RESCHEDULE as usize,
                _ => i,
            };
            let gate = if matches!(v, 3 | 4 | 128) {
                0xee00
            } else {
                0x8e00
            };
            let ist = match v {
                14 => 1,
                2 | 8 | 18 => 2,
                _ => 0,
            };
            idt.add(v).write([
                (0x18 << 16) | (addr as u32 & 0xffff),
                (addr as u32 & 0xffff0000) | gate | ist,
                (addr >> 32) as u32,
                0,
            ]);
        }
        // A spurious local APIC interrupt requires only IRET, no EOI.
        for (vector, addr) in [
            (255, ap_irq as *const () as usize),
            (241, ap_wake as *const () as usize),
        ] {
            idt.add(vector).write([
                (0x18 << 16) | (addr as u32 & 0xffff),
                (addr as u32 & 0xffff0000) | 0x8e00,
                (addr >> 32) as u32,
                0,
            ]);
        }
        install_cpu(addr_of_mut!(BSP), [0x34000, 0x8e000, 0x39000]);
        for (port, data) in [
            (0x20, 0x11),
            (0xa0, 0x11),
            (0x21, 0x20),
            (0xa1, 0x28),
            (0x21, 0x04),
            (0xa1, 0x02),
            (0x21, 0x01),
            (0xa1, 0x01),
            (0x21, 0xec),
            (0xa1, 0xff),
        ] {
            outb(port, data);
            outb(0x80, 0);
        }
        let divisor = 11932u16;
        outb(0x43, 0x34);
        outb(0x40, divisor as u8);
        outb(0x40, (divisor >> 8) as u8);
        outb(COM1 + 1, 1);
    }
}

// Also called immediately after returning from Ring 3, still with IF=0.
pub unsafe fn irq(vector: u64, user: bool) {
    if matches!(vector, 39 | 47) {
        let pic = if vector == 39 { 0x20 } else { 0xa0 };
        outb(pic, 0x0b);
        if inb(pic) & 0x80 == 0 {
            if vector == 47 {
                outb(0x20, 0x20)
            }
            return;
        }
    }
    if vector >= 40 {
        crate::net::irq(vector as u8 - 32);
    }
    if vector == 32 {
        TICKS.fetch_add(1, Relaxed);
        crate::smp::tick(user);
    }
    if matches!(vector, 32 | 33 | 36 | 44) {
        // Bounded work. The timer also catches a lost edge or short FIFO.
        let q = &mut *INPUT.0.get();
        for _ in 0..64 {
            let Some(b) = Serial.read_byte() else { break };
            q.push(Input::Serial(b));
        }
        for _ in 0..16 {
            let status = inb(0x64);
            if status == 0xff || status & 1 == 0 {
                break;
            }
            let b = inb(0x60);
            PS2_BYTES.fetch_add(1, Relaxed);
            if status & 0x20 == 0 {
                if !crate::usb::KEYBOARD.load(Relaxed) {
                    q.push(Input::Scan(b))
                }
            } else if crate::video::active() && !crate::usb::MOUSE.load(Relaxed) {
                q.push(Input::Mouse(b))
            }
        }
    }
    if vector >= 40 {
        outb(0xa0, 0x20)
    }
    outb(0x20, 0x20);
}

pub fn reason(f: &Frame) -> &'static str {
    match f.vector {
        0 => "divide error",
        1 => "debug",
        2 => "NMI",
        3 => "breakpoint",
        4 => "overflow",
        5 => "bounds",
        6 => "invalid opcode",
        7 => "device unavailable",
        8 => "double fault",
        10 => "invalid TSS",
        11 => "segment missing",
        12 => "stack fault",
        13 => "general protection",
        14 => match (f.error & 1 != 0, f.error & 16 != 0, f.error & 2 != 0) {
            (true, true, _) => "protection execute",
            (true, false, true) => "protection write",
            (true, false, false) => "protection read",
            (false, true, _) => "not-present execute",
            (false, false, true) => "not-present write",
            (false, false, false) => "not-present read",
        },
        16 => "x87 fault",
        17 => "alignment",
        18 => "machine check",
        19 => "SIMD fault",
        _ => "CPU exception",
    }
}

#[no_mangle]
extern "C" fn kernel_trap(frame: &Frame, addr: u64) {
    if (32..48).contains(&frame.vector) {
        unsafe { irq(frame.vector, false) }
    } else if frame.vector == crate::smp::RESCHEDULE {
        crate::smp::eoi()
    } else {
        fatal(frame, addr)
    }
}
pub fn fatal(f: &Frame, addr: u64) -> ! {
    unsafe { asm!("cli") }
    for (name, value) in [
        (
            if f.vector == 14 {
                "PAGE FAULT addr="
            } else {
                "FATAL CR2="
            },
            addr,
        ),
        (" error=", f.error),
        (" rip=", f.rip),
        (" rsp=", f.rsp),
        (" cs=", f.cs),
        (" flags=", f.flags),
        (" vector=", f.vector),
    ] {
        Serial.write_str(name);
        for b in value.to_be_bytes() {
            Serial.write_hex_byte(b)
        }
    }
    Serial.write_str(" ");
    Serial.write_str(reason(f));
    Serial.write_str("\r\n");
    loop {
        unsafe { asm!("hlt") }
    }
}
