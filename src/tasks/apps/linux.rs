//! Static x86-64 Linux profile. No Linux register frame is passed to the
//! native decoder. Both ABIs use the same RustFS leases, pipe and TTY code.
//! Numbers/layout: linux v6.12 arch/x86/{entry/syscalls,include/uapi/asm}.
use super::*;

pub(super) fn load_error(reason: &str) -> u64 {
    match reason {
        "ELF: dynamic/PIE unsupported" | "ELF: dynamic linking unsupported"
        | "ELF: interpreter unsupported" => ELINUX_DYNAMIC,
        "ELF: need x86-64" | "ELF: need ELF64 little-endian v1" => ELINUX_ARCH,
        "ELF: CPU lacks SYSCALL" => ELINUX_CPU,
        _ => errno(reason),
    }
}

// Don't leak private save/recovery codes (115/116 mean something else
// in Linux). BLOCKED is a supervisor retry, never returned as -errno.
fn linux_errno(n: u64) -> u64 {
    match n {
        BLOCKED | ENOENT | EINTR | EIO | E2BIG | ENOEXEC | EBADF | EAGAIN
        | ENOMEM | EACCES | EFAULT | EBUSY | EEXIST | ENODEV | ENOTDIR
        | EISDIR | EINVAL | EMFILE | ENOSPC | ESPIPE | EPIPE | ERANGE | 36 | ENOSYS => n,
        _ => EIO,
    }
}

// Don't fault on an unmapped page just beyond the terminating zero.
fn path(pid: u32, addr: u64) -> Sys<Span> {
    let mut bytes = [0; 513];
    let mut used = 0;
    while used < bytes.len() {
        let start = addr.checked_add(used as u64).ok_or(EFAULT)?;
        let n = (PAGE - start as usize % PAGE).min(bytes.len() - used);
        let part = &mut bytes[used..used + n];
        input(pid, start, part)?;
        if let Some(i) = part.iter().position(|&b| b == 0) {
            let len = (used + i) as u64;
            if len == 0 { return Err(ENOENT); }
            return Ok(Span { addr, len });
        }
        used += n;
    }
    Err(36) // ENAMETOOLONG
}

fn at_path(pid: u32, dirfd: u64, addr: u64) -> Sys<Span> {
    if dirfd as i32 != -100 { // AT_FDCWD; absolute paths ignore dirfd
        let mut b = [0];
        input(pid, addr, &mut b)?;
        if b[0] != b'/' { return Err(EBADF); }
    }
    path(pid, addr)
}

fn flags(bits: u64) -> Sys<u64> {
    let bits = bits as u32;
    const CREATE: u32 = 0o100;
    const EXCL: u32 = 0o200;
    const TRUNC: u32 = 0o1000;
    const APPEND: u32 = 0o2000;
    const LARGEFILE: u32 = 0o100000;
    if bits & !(3 | CREATE | EXCL | TRUNC | APPEND | LARGEFILE) != 0 {
        return Err(EINVAL);
    }
    let mut out = match bits & 3 {
        0 => O_READ,
        1 => O_WRITE,
        2 => O_READ | O_WRITE,
        _ => return Err(EINVAL),
    };
    for (flag, native) in [(CREATE, O_CREATE), (EXCL, O_EXCL), (TRUNC, O_TRUNC), (APPEND, O_APPEND)] {
        if bits & flag != 0 { out |= native; }
    }
    Ok(out)
}

// The Linux x86-64 structure is NOT FileInfo. Expose kind, resolved ID,
// size and block unit; RustFS has no POSIX uid/gid, modes or timestamps.
pub(super) fn stat(pid: u32, dst: u64, id: u64, size: u64, kind: u32) -> Sys<()> {
    let mut b = [0; 144];
    b[8..16].copy_from_slice(&id.to_le_bytes());
    b[16..24].copy_from_slice(&1u64.to_le_bytes());
    b[24..28].copy_from_slice(&kind.to_le_bytes());
    b[48..56].copy_from_slice(&size.to_le_bytes());
    b[56..64].copy_from_slice(&512u64.to_le_bytes());
    output(pid, dst, &b)
}

fn transfer(fd: u64, addr: u64, n: u64, read: bool) -> FileOp {
    // Limit a single service turn, not the stream. Like a short read in
    // Linux this only requires a valid user mapping for the portion copied.
    FileOp::Transfer { fd, buffer: Span { addr, len: n.min(8192) }, read }
}

// One iovec at a time; don't retry a successfully transferred prefix if
// a later vector would block. Native clients observe the same pipe state.
fn vector(pid: u32, f: Frame, fs: &mut Fs, c: &mut Console) -> Sys {
    if f.rdx > 1024 { return Err(EINVAL); } // Linux UIO_MAXIOV
    let fd = f.rdi as u32 as u64;
    let read = f.rax == 19;
    check(pid, f.rsi, f.rdx * 16, false)?;
    let mut sum = 0;
    let mut empty = true;
    for i in 0..f.rdx {
        let mut b = [0; 16];
        input(pid, f.rsi + 16 * i, &mut b)?;
        let addr = u64::from_le_bytes(b[..8].try_into().unwrap());
        let n = u64::from_le_bytes(b[8..].try_into().unwrap());
        if n == 0 { continue; }
        empty = false;
        let op = transfer(fd, addr, n.min(8192 - sum), read);
        match file_dispatch(pid, op, fs, c) {
            Ok(k) => {
                sum += k;
                if k != n || sum == 8192 { break; }
            }
            Err(_) if sum != 0 => break,
            Err(e) => return Err(e),
        }
    }
    if empty {
        // Even a zero-length write to a closed fd must report EBADF.
        return file_dispatch(pid, transfer(fd, 0, 0, read), fs, c);
    }
    Ok(sum)
}

fn arch(pid: u32, op: u64, addr: u64) -> Sys {
    match op {
        0x1002 => { // ARCH_SET_FS
            if addr != 0 { check(pid, addr, 1, false)?; }
            with(|s| s.procs[pid].task.ctx.fs_base = addr);
        }
        0x1003 => {
            let fs = with(|s| s.procs[pid].task.ctx.fs_base);
            output(pid, addr, &fs.to_le_bytes())?;
        }
        _ => return Err(EINVAL),
    }
    Ok(0)
}

fn run(pid: u32, f: Frame, fs: &mut Fs, c: &mut Console) -> Sys {
    let fd = f.rdi as u32 as u64;
    let op = match f.rax {
        0 | 1 => transfer(fd, f.rsi, f.rdx, f.rax == 0),
        2 | 257 => {
            if c.editing.is_some() { return Err(BLOCKED); }
            let (path, bits) = if f.rax == 2 {
                (path(pid, f.rdi)?, f.rsi)
            } else {
                (at_path(pid, fd, f.rsi)?, f.rdx)
            };
            FileOp::Open(path, flags(bits)?)
        }
        3 => FileOp::Close(fd),
        4 => FileOp::Path(path(pid, f.rdi)?, Action::LinuxStat(f.rsi)),
        5 => FileOp::LinuxFstat(fd, f.rsi),
        8 => FileOp::Seek(fd, f.rsi as i64, f.rdx as u32 as u64),
        19 | 20 => return vector(pid, f, fs, c),
        32 => FileOp::Dup(fd),
        39 | 186 => return Ok(pid as u64), // single thread, tid == pid
        60 | 231 => {
            let clear = with(|s| s.procs[pid].resources.app.as_ref().unwrap().clear_tid);
            if clear != 0 {
                let _ = output(pid, clear, &[0; 4]);
            }
            with(|s| s.finish(pid, f.rdi as u8));
            return Ok(0);
        }
        158 => return arch(pid, f.rdi, f.rsi),
        218 => {
            // No CLONE_VM or futex waiters in this profile. Store only a
            // virtual address, never a borrowed user pointer.
            with(|s| s.procs[pid].resources.app.as_mut().unwrap().clear_tid = f.rdi);
            return Ok(pid as u64);
        }
        228 if f.rdi as i32 == 1 => { // CLOCK_MONOTONIC
            let ms = idle::now() * TICK_MS;
            let ts = [ms / 1000, (ms % 1000) * 1_000_000].map(u64::to_le_bytes);
            output(pid, f.rsi, ts.as_flattened())?;
            return Ok(0);
        }
        228 => return Err(EINVAL),
        262 => {
            if f.r10 != 0 { return Err(EINVAL); }
            FileOp::Path(at_path(pid, fd, f.rsi)?, Action::LinuxStat(f.rdx))
        }
        _ => return Err(ENOSYS),
    };
    file_dispatch(pid, op, fs, c)
}

pub(super) fn io_change(n: u64) -> bool {
    matches!(n, 0 | 1 | 3 | 19 | 20)
}

fn name(n: u64) -> &'static str {
    match n {
        0 => "read", 1 => "write", 2 => "open", 3 => "close",
        4 => "stat", 5 => "fstat", 8 => "lseek", 19 => "readv",
        20 => "writev", 32 => "dup", 39 => "getpid", 60 => "exit",
        158 => "arch_prctl", 186 => "gettid", 218 => "set_tid_address",
        228 => "clock_gettime", 231 => "exit_group", 257 => "openat",
        262 => "newfstatat", _ => "unknown",
    }
}

pub(super) fn dispatch(pid: u32, f: Frame, fs: &mut Fs, c: &mut Console) -> Sys {
    let trace = with(|s| s.procs[pid].resources.app.as_ref().unwrap().linux_trace);
    let result = run(pid, f, fs, c).map_err(linux_errno);
    if trace && result != Err(BLOCKED) {
        use core::fmt::Write;
        let code = result.unwrap_or_else(u64::wrapping_neg) as i64;
        let _ = write!(crate::Serial, "linux pid={pid} nr={} name={} result={code}\r\n",
                       f.rax, name(f.rax));
    }
    if result == Err(EPIPE) && matches!(f.rax, 1 | 20) {
        // Default disposition of SIGPIPE. There are no signal handlers.
        with(|s| s.finish(pid, 128 + 13));
    }
    result
}
