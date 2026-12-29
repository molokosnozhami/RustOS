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
