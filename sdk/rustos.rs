#![allow(dead_code)]
include!("abi.rs");

/// # Safety
/// Caller must supply valid live borrows for the selected operation, and
/// relinquish all pointers to pages before releasing them.
pub unsafe fn call(mut nr: u64, args: [u64; 5]) -> i64 {
    unsafe {
        core::arch::asm!("int 0x80",inout("rax") nr,in("rdi") args[0],
        in("rsi") args[1],in("rdx") args[2],in("r10") args[3],in("r8") args[4]);
    }
    nr as i64
}
pub fn pid() -> u32 {
    unsafe { call(SYS_PID, [0; 5]) as u32 }
}
pub fn time_ms() -> u64 {
    unsafe { call(SYS_TIME, [0; 5]) as u64 }
}
pub fn sleep_ms(ms: u64) -> i64 {
    unsafe { call(SYS_SLEEP, [ms, 0, 0, 0, 0]) }
}
#[repr(C)]
#[derive(Clone, Copy)]
pub struct WaitSource {
    pub fd: u32,
    pub event: u32,
}
impl WaitSource {
    pub const fn read(fd: u32) -> Self {
        Self {
            fd,
            event: WAIT_READ as u32,
        }
    }
    pub const fn write(fd: u32) -> Self {
        Self {
            fd,
            event: WAIT_WRITE as u32,
        }
    }
    pub const fn child(pid: u32) -> Self {
        Self {
            fd: pid,
            event: WAIT_CHILD as u32,
        }
    }
    pub const GUI: Self = Self {
        fd: 0,
        event: WAIT_GUI as u32,
    };
    pub const CHILD: Self = Self::child(0);
}
/// Bit i: source i ready. Zero: absolute deadline (ms). Negative: -errno.
pub fn wait_any(sources: &[WaitSource], until: u64) -> i64 {
    unsafe {
        call(
            SYS_WAIT_ANY,
            [
                sources.as_ptr() as u64,
                sources.len() as u64,
                until,
                WAIT_VERSION,
                0,
            ],
        )
    }
}
/// Interrupt a direct child's in-flight v1 wait, never its next one.
pub fn wait_cancel(child: u32) -> i64 {
    unsafe { call(SYS_WAIT_CANCEL, [child as u64, 0, 0, 0, 0]) }
}
pub fn write(fd: u32, b: &[u8]) -> i64 {
    unsafe {
        call(
            SYS_WRITE,
            [fd as u64, b.as_ptr() as u64, b.len() as u64, 0, 0],
        )
    }
}
pub fn read(fd: u32, b: &mut [u8]) -> i64 {
    unsafe {
        call(
            SYS_READ,
            [fd as u64, b.as_mut_ptr() as u64, b.len() as u64, 0, 0],
        )
    }
}
pub fn print(mut b: &[u8]) {
    while !b.is_empty() {
        let n = write(1, b);
        if n <= 0 {
            return;
        }
        b = &b[n as usize..];
    }
}
pub fn open(p: &str, flags: u64) -> i64 {
    unsafe { call(SYS_OPEN, [p.as_ptr() as u64, p.len() as u64, flags, 0, 0]) }
}
pub fn close(fd: u32) -> i64 {
    unsafe { call(SYS_CLOSE, [fd as u64, 0, 0, 0, 0]) }
}
pub fn spawn(args: &[u8]) -> i64 {
    unsafe {
        call(
            SYS_SPAWN,
            [args.as_ptr() as u64, args.len() as u64, 0, 0, 0],
        )
    }
}
pub fn wait(pid: u32) -> i64 {
    unsafe { call(SYS_WAIT, [pid as u64, 0, 0, 0, 0]) }
}
pub fn exit(code: u8) -> ! {
    unsafe {
        call(SYS_EXIT, [code as u64, 0, 0, 0, 0]);
        core::arch::asm!("ud2", options(noreturn));
    }
}
#[panic_handler]
fn panic(_: &core::panic::PanicInfo) -> ! {
    exit(101)
}

pub fn exec(args: &[u8]) -> i64 {
    unsafe { call(SYS_EXEC, [args.as_ptr() as u64, args.len() as u64, 0, 0, 0]) }
}
/// Prepare an explicitly selected Linux image, stopped. Both blocks contain
/// NUL-terminated strings. Trace requires CAP_ADMIN.
pub fn prepare_linux(args: &[u8], env: &[u8], batch: u32, trace: bool) -> i64 {
    unsafe {
        call(
            SYS_LINUX_PREPARE,
            [
                args.as_ptr() as u64,
                args.len() as u64,
                env.as_ptr() as u64,
                env.len() as u64,
                batch as u64 | ((trace as u64) << 32),
            ],
        )
    }
}
/// Replace this image with a Linux program. Returns only on failure.
pub fn exec_linux(args: &[u8], env: &[u8]) -> i64 {
    unsafe {
        call(
            SYS_LINUX_EXEC,
            [
                args.as_ptr() as u64,
                args.len() as u64,
                env.as_ptr() as u64,
                env.len() as u64,
                0,
            ],
        )
    }
}
pub fn dup(fd: u32) -> i64 {
    unsafe { call(SYS_DUP, [fd as u64, 0, 0, 0, 0]) }
}
pub fn seek(fd: u32, delta: i64, origin: u32) -> i64 {
    unsafe { call(SYS_SEEK, [fd as u64, delta as u64, origin as u64, 0, 0]) }
}
pub fn getcwd(b: &mut [u8]) -> i64 {
    unsafe { call(SYS_GETCWD, [b.as_mut_ptr() as u64, b.len() as u64, 0, 0, 0]) }
}
pub fn list(p: &str, i: u64, b: &mut [u8]) -> i64 {
    unsafe {
        call(
            SYS_LIST,
            [
                p.as_ptr() as u64,
                p.len() as u64,
                i,
                b.as_mut_ptr() as u64,
                b.len() as u64,
            ],
        )
    }
}
pub fn stat(p: &str, out: &mut [u64; 3]) -> i64 {
    unsafe {
        call(
            SYS_STAT,
            [
                p.as_ptr() as u64,
                p.len() as u64,
                out.as_mut_ptr() as u64,
                0,
                0,
            ],
        )
    }
}
pub fn unlink(p: &str) -> i64 {
    unsafe { call(SYS_UNLINK, [p.as_ptr() as u64, p.len() as u64, 0, 0, 0]) }
}
pub fn rename(p: &str, q: &str) -> i64 {
    unsafe {
        call(
            SYS_RENAME,
            [
                p.as_ptr() as u64,
                p.len() as u64,
                q.as_ptr() as u64,
                q.len() as u64,
                0,
            ],
        )
    }
}
/// # Safety
/// Before shrinking the heap, drop all references to the released pages.
pub unsafe fn pages(delta: i64) -> i64 {
    unsafe { call(SYS_PAGES, [delta as u64, 0, 0, 0, 0]) }
}
pub fn rights() -> i64 {
    unsafe { call(SYS_RIGHTS, [0; 5]) }
}
pub fn spawn_limited(args: &[u8], mask: u64, path: &str) -> i64 {
    unsafe {
        call(
            SYS_LIMIT,
            [
                args.as_ptr() as u64,
                args.len() as u64,
                mask,
                path.as_ptr() as u64,
                path.len() as u64,
            ],
        )
    }
}
pub fn realtime_utc() -> i64 {
    unsafe { call(SYS_REALTIME, [0; 5]) }
}
pub fn random_bytes(dst: &mut [u8]) -> i64 {
    unsafe { call(SYS_RANDOM, [dst.as_mut_ptr() as u64, dst.len() as u64, 0, 0, 0]) }
}

pub mod pcm {
    use super::*;
    pub const READY: WaitSource = WaitSource { fd: 0, event: WAIT_PCM as u32 };
    #[repr(C)]
    #[derive(Default)]
    pub struct Status {
        pub played: u64,
        pub queued: u64,
        pub free: u64,
        pub underruns: u64,
        pub overflows: u64,
        pub resets: u64,
        pub volume: u64,
        pub paused: u64,
    }
    fn ctl(op: u64, arg: u64) -> i64 {
        unsafe { call(SYS_PCM, [op, arg, 0, 0, 0]) }
    }
    pub fn query() -> i64 { ctl(PCM_QUERY, 0) }
    pub fn open() -> i64 { ctl(PCM_OPEN, 0) }
    pub fn write(frames: &[[i16; 2]]) -> i64 {
        unsafe { call(SYS_PCM, [PCM_WRITE, frames.as_ptr() as u64, frames.len() as u64, 0, 0]) }
    }
    pub fn pause(paused: bool) -> i64 { ctl(PCM_PAUSE, paused as u64) }
    pub fn reset() -> i64 { ctl(PCM_RESET, 0) }
    pub fn volume(percent: u8) -> i64 { ctl(PCM_VOLUME, percent as u64) }
    pub fn status(out: &mut Status) -> i64 { ctl(PCM_STATUS, out as *mut Status as u64) }
    pub fn drain() -> i64 { ctl(PCM_DRAIN, 0) }
    pub fn close() -> i64 { ctl(PCM_CLOSE, 0) }
}
