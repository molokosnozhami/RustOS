//! A prepared task is present but stopped. Only its parent can wire
//! descriptors before starting the entire batch.
use super::*;
pub(super) fn prepare(pid: u32, f: Frame, fs: &mut Fs, c: &Console) -> Sys {
    let mut args = crate::Buffer::<u8, { elf::PACK }>::filled(0).map_err(errno)?;
    let mut env = [0; elf::ARG_BYTES];
    let args = args.get_mut(..f.rsi as usize).ok_or(E2BIG)?;
    let env = env.get_mut(..f.r10 as usize).ok_or(E2BIG)?;
    input(pid, f.rdi, args)?;
    input(pid, f.rdx, env)?;
    let mask = rights::mask(pid);
    if matches!(f.rax, SYS_LINUX_PREPARE | SYS_LINUX_EXEC) {
        rights::executable(pid, args)?;
        if f.rax == SYS_LINUX_EXEC {
            if f.r8 != 0 { return Err(EINVAL); }
            return replace(fs, pid, args, env, true).map(|_| 0).map_err(linux::load_error);
        }
        let trace = f.r8 & (1 << 32) != 0;
        if trace && mask & CAP_ADMIN == 0 { return Err(EACCES); }
        let batch = u32::try_from(f.r8 & !(1 << 32)).map_err(|_| EINVAL)?;
        if batch != 0 { with(|s| check_child(s, pid, batch))?; }
        return start_profile(fs, pid, args, env, Some((batch, c.root)), None, Some(trace))
            .map(u64::from).map_err(linux::load_error);
    }
    if f.r8 == u64::MAX - 1 {
        if mask & (CAP_ADMIN | CAP_BROWSER) == 0 || !args.starts_with(b"/bin/raster\0") {
            return Err(EACCES);
        }
        return start(fs, pid, args, env, Some((0, c.root)), Some(rights::Rights::RASTER_WORKER))
            .map(u64::from)
            .map_err(errno);
    }
    // No inherited terminal, files, clipboard or execution rights. CONNECT
    // will supply only stdout before this stopped network child runs.
    if f.r8 == u64::MAX {
        if mask & CAP_BROWSER != 0 && !args.starts_with(b"/bin/net\0--stream\0") {
            return Err(EACCES);
        }
        if mask & (CAP_BROWSER | CAP_NET) == 0 {
            return Err(EACCES);
        }
        rights::executable(pid, args)?;
        return start(fs, pid, args, env, Some((0, c.root)), Some(rights::Rights::NETWORK_WORKER))
            .map(u64::from)
            .map_err(errno);
    }
    let batch = u32::try_from(f.r8).map_err(|_| EINVAL)?;
    if batch != 0 {
        with(|s| check_child(s, pid, batch))?;
    }
    rights::executable(pid, args)?;
    start(fs, pid, args, env, Some((batch, c.root)), None)
        .map(u64::from)
        .map_err(errno)
}
fn check_child(s: &Scheduler, parent: u32, id: u32) -> Sys<()> {
    let p = s.procs.get(id).ok_or(ECHILD)?;
    if p.parent != parent || !p.resources.app.as_ref().is_some_and(|a| a.staged) {
        return Err(EACCES);
    }
    Ok(())
}
// Transfer launch data without expanding argv or the initial stack.
// One page per call, only to the caller's own not-yet-started process.
// The caller chooses neither the destination address nor its permissions.
pub(super) fn seed(pid: u32, f: Frame) -> Sys {
    if f.rdi == 0 {
        return Ok(elf::HEAP as u64);
    }
    let child = u32::try_from(f.rdi).map_err(|_| ECHILD)?;
    with(|s| {
        check_child(s, pid, child)?;
        if s.procs[child].resources.space.linux() { return Err(EACCES); }
        Ok(())
    })?;
    let mut page = [0; PAGE];
    let bytes = page
        .get_mut(..f.rdx as usize)
        .filter(|b| !b.is_empty())
        .ok_or(EINVAL)?;
    input(pid, f.rsi, bytes)?;
    let base = pages(child, 1)?;
    if let Err(e) = output(child, base, bytes) {
        pages(child, -1)?;
        return Err(e);
    }
    Ok(base)
}
pub(super) fn connect(pid: u32, f: Frame) -> Sys {
    let reader = u32::try_from(f.rdi).map_err(|_| EINVAL)?;
    let writer = u32::try_from(f.rsi).map_err(|_| EINVAL)?;
    if reader == writer {
        return Err(EINVAL);
    }
    with(|s| {
        let capture = reader == 0;
        if !capture {
            check_child(s, pid, reader)?;
        }
        check_child(s, pid, writer)?;
        let reader = if capture { pid } else { reader };
        let mut r = s.procs[reader].resources.app.take().unwrap();
        let result = r.files.connect(
            &mut s.procs[writer].resources.app.as_mut().unwrap().files,
            capture,
        );
        s.procs[reader].resources.app = Some(r);
        result
    })
}
pub(super) fn redirect(pid: u32, f: Frame, fs: &mut Fs) -> Sys {
    let id = if f.rdi == 0 {
        pid
    } else {
        u32::try_from(f.rdi).map_err(|_| EINVAL)?
    };
    let mut app = with(|s| {
        if id != pid {
            check_child(s, pid, id)?
        }
        Ok::<_, u64>(s.procs[id].resources.app.take().unwrap())
    })?;
    let result = app.files.redirect(
        pid,
        fs,
        f.rsi,
        Span {
            addr: f.rdx,
            len: f.r10,
        },
        f.r8,
    );
    with(|s| s.procs[id].resources.app = Some(app));
    result
}

pub(super) fn control(pid: u32, id: u32, op: u64, c: &mut Console) -> Sys {
    if op == 0 {
        if pid == c.root {
            c.give(pid, true)
        }
        return Ok(0);
    }
    if id <= SHELL || !(1..=6).contains(&op) {
        return Err(EINVAL);
    }
    let root = pid == c.root;
    if root && id == pid {
        return Err(EACCES);
    }
    with(|s| {
        let mut cursor = s.procs.first;
        let mut found = false;
        while cursor != 0 {
            let child = cursor;
            let p = &s.procs[child];
            cursor = p.order.next;
            let member = if root {
                p.pgid == id
                    && p.resources
                        .app
                        .as_ref()
                        .is_some_and(|a| c.pty.as_ref().map_or(a.desk == 0, |_| a.frame == pid))
            } else {
                p.parent == pid && p.resources.app.as_ref().is_some_and(|a| a.batch == id)
            };
            if !member || p.resources.app.is_none() {
                continue;
            }
            found = true;
            match op {
                1 | 2 => {
                    s.procs[child].resources.app.as_mut().unwrap().staged = false;
                    if s.procs[child].task.stopped {
                        let t = &mut s.procs[child].task;
                        t.stopped = false;
                        if t.state == State::Park {
                            t.state = State::Request
                        }
                        s.enqueue(child);
                    }
                }
                3 => {
                    s.signal(child, Signal::Stop).map_err(|_| EINVAL)?;
                }
                4..=6 => s.finish(
                    child,
                    match op {
                        4 => 137,
                        5 => 130,
                        _ => 143,
                    },
                ),
                _ => unreachable!(),
            }
        }
        if !found {
            return Err(ECHILD);
        }
        if root && op == 1 {
            c.give(id, false)
        }
        s.notify_io();
        Ok(0)
    })
}

pub(super) fn observe(pid: u32, f: Frame) -> Sys {
    let id = u32::try_from(f.rdi).map_err(|_| ECHILD)?;
    with(|s| {
        if id == 0 && f.rsi == 0 {
            return Ok(s.procs[pid].unread as u64);
        }
        if let Some(e) = s.wait(pid, id).map_err(|_| ECHILD)? {
            return Ok(e.code as u64);
        }
        if s.procs[id].task.stopped {
            return Ok(257);
        }
        if f.rsi != 0 {
            return Err(BLOCKED);
        }
        Ok(256)
    })
}
pub(super) fn directory(pid: u32, f: Frame, fs: &mut Fs) -> Sys {
    let mut b = [0; 512];
    let path = b.get_mut(..f.rsi as usize).ok_or(EINVAL)?;
    input(pid, f.rdi, path)?;
    match f.rdx {
        0 => fs.cd(path),
        1 => fs.mkdir(path),
        2 => {
            let id = fs.metadata(path).map_err(errno)?.0;
            rights::unpinned(id)?;
            let mut used = false;
            with(|s| {
                s.procs
                    .visit_mut(|p| used |= p.resources.app.as_ref().is_some_and(|a| a.cwd == id))
            });
            if used {
                return Err(EBUSY);
            }
            fs.remove(path, true)
        }
        _ => return Err(EINVAL),
    }
    .map_err(errno)?;
    if f.rdx == 0 {
        with(|s| s.procs[pid].resources.app.as_mut().unwrap().cwd = fs.cwd_id())
    }
    Ok(0)
}
pub(super) fn tty(pid: u32, f: Frame, c: &mut Console) -> Sys {
    let tty = with(|s| {
        s.procs[pid]
            .resources
            .app
            .as_ref()
            .unwrap()
            .files
            .tty(f.rdi)
    });
    if f.rsi == 0 {
        return Ok(tty as u64);
    }
    if !tty || !c.owns(pid) {
        return Err(EACCES);
    }
    match f.rsi {
        1 | 2 => {
            c.set_raw(f.rsi == 1);
            Ok(0)
        }
        3 => Ok(c.pty.as_ref().map_or((25 << 16) | 80, |p| p.borrow().size)),
        4 | 5 => {
            if f.rsi == 4 && with(|s| s.procs[pid].unread != 0) {
                return Err(EINTR);
            }
            match c
                .app_read()
                .ok_or(if f.rsi == 5 { EAGAIN } else { BLOCKED })?
                .map_err(errno)?
            {
                Some(b) => Ok(b as u64),
                None => Ok(4),
            }
        }
        _ => Err(EINVAL),
    }
}

// Fixed-width LE records. All rendering, pagination and styling live in box.
pub(super) fn info(pid: u32, f: Frame, fs: &mut Fs) -> Sys {
    let mut fields = [0u64; 12];
    let mut name = [0u8; 32];
    match f.rdi {
        0 => {
            let m = memory::stats();
            let t = snapshot();
            let bytes = m.info.usable;
            fields = [
                bytes / 1024,
                m.free as u64 * 4,
                m.image as u64 / 1024,
                m.tables as u64,
                m.heap_bytes as u64,
                m.peak as u64,
                t.active as u64,
                t.handles as u64,
                t.ticks,
                // ABI v1 reports fractions of elapsed wall ticks.
                t.user / crate::smp::count() as u64,
                t.idle / crate::smp::count() as u64,
                t.statuses as u64,
            ];
        }
        1 => {
            let (total, free, nodes) = fs.space().map_err(errno)?;
            fields[..4].copy_from_slice(&[total, free, nodes, fs.version()]);
        }
        2 => {
            let id = u32::try_from(f.rsi).map_err(|_| EINVAL)?;
            let found = with(|s| {
                let p = s.procs.get(if id == 0 { s.procs.first } else { id })?;
                fields[..7].copy_from_slice(&[
                    p.pid as u64,
                    p.parent as u64,
                    p.pgid as u64,
                    p.resources.kib as u64,
                    p.task.cpu_ticks() * TICK_MS,
                    p.order.next as u64,
                    if p.task.stopped {
                        2
                    } else if matches!(p.task.state, State::Ready | State::Running(_)) {
                        0
                    } else {
                        1
                    },
                ]);
                if let Some(app) = &p.resources.app {
                    name = app.name
                } else {
                    let b = p.name().as_bytes();
                    name[..b.len()].copy_from_slice(b);
                }
                Some(())
            });
            if found.is_none() {
                return Ok(0);
            }
        }
        _ => return Err(EINVAL),
    }
    let mut bytes = [0; 128];
    for (i, n) in fields.iter().enumerate() {
        bytes[i * 8..i * 8 + 8].copy_from_slice(&n.to_le_bytes())
    }
    bytes[96..].copy_from_slice(&name);
    if f.r10 < 128 {
        return Err(ERANGE);
    }
    output(pid, f.rdx, &bytes)?;
    Ok(128)
}
